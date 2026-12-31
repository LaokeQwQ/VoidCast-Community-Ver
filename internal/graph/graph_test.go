package graph

import (
	"errors"
	"testing"
)

func TestPullBasedLazyCookingSkipsDeadAndCleanBranches(t *testing.T) {
	var g RenderGraph
	g.Reset()

	// Live chain: srcTop -> comp -> outTop
	srcTop, _ := g.AddNode(NodeTOP)
	chopLFO, _ := g.AddNode(NodeCHOP)
	comp, _ := g.AddNode(NodeCompute)
	outTop, _ := g.AddNode(NodeTOP)

	// Dead/unreferenced branch: deadA -> deadB (never connected to outTop)
	deadA, _ := g.AddNode(NodeTOP)
	deadB, _ := g.AddNode(NodeCompute)

	if err := g.Connect(srcTop, comp); err != nil {
		t.Fatal(err)
	}
	if err := g.Connect(chopLFO, comp); err != nil {
		t.Fatal(err)
	}
	if err := g.Connect(comp, outTop); err != nil {
		t.Fatal(err)
	}
	if err := g.Connect(deadA, deadB); err != nil {
		t.Fatal(err)
	}
	if err := g.SetOutput(outTop); err != nil {
		t.Fatal(err)
	}

	// Frame 1: all 4 live nodes cook; dead branch does ZERO work.
	s1, err := g.Evaluate()
	if err != nil {
		t.Fatalf("Evaluate frame 1: %v", err)
	}
	if s1.NodesVisited != 4 || s1.NodesCooked != 4 {
		t.Fatalf("frame 1 stats = %+v, want visited=4 cooked=4", s1)
	}
	if g.Nodes[deadA].CookCount != 0 || g.Nodes[deadB].CookCount != 0 {
		t.Fatalf("dead branch cooked unexpectedly: deadA=%d deadB=%d",
			g.Nodes[deadA].CookCount, g.Nodes[deadB].CookCount)
	}

	// Frame 2: nothing dirty -> visited=4, cooked=0!
	s2, err := g.Evaluate()
	if err != nil {
		t.Fatalf("Evaluate frame 2: %v", err)
	}
	if s2.NodesVisited != 4 || s2.NodesCooked != 0 {
		t.Fatalf("frame 2 stats = %+v, want visited=4 cooked=0", s2)
	}

	// Frame 3: mark only chopLFO dirty -> chopLFO, comp, outTop cook (3 nodes); srcTop stays clean!
	if err := g.MarkDirty(chopLFO); err != nil {
		t.Fatal(err)
	}
	s3, err := g.Evaluate()
	if err != nil {
		t.Fatalf("Evaluate frame 3: %v", err)
	}
	if s3.NodesCooked != 3 {
		t.Fatalf("frame 3 cooked = %d, want 3", s3.NodesCooked)
	}
	if g.Nodes[srcTop].CookCount != 1 {
		t.Fatalf("clean upstream srcTop CookCount = %d, want 1", g.Nodes[srcTop].CookCount)
	}
	if g.Nodes[chopLFO].CookCount != 2 || g.Nodes[comp].CookCount != 2 || g.Nodes[outTop].CookCount != 2 {
		t.Fatalf("dirty downstream did not propagate cleanly")
	}
}

func TestGraphCycleDetection(t *testing.T) {
	var g RenderGraph
	g.Reset()
	a, _ := g.AddNode(NodeTOP)
	b, _ := g.AddNode(NodeTOP)
	_ = g.Connect(a, b)
	_ = g.Connect(b, a)
	_ = g.SetOutput(b)
	if _, err := g.Evaluate(); !errors.Is(err, ErrCycleDetected) {
		t.Fatalf("expected ErrCycleDetected, got %v", err)
	}
}

func TestGraphZeroAllocs(t *testing.T) {
	var g RenderGraph
	g.Reset()
	a, _ := g.AddNode(NodeTOP)
	b, _ := g.AddNode(NodeCompute)
	c, _ := g.AddNode(NodeTOP)
	_ = g.Connect(a, b)
	_ = g.Connect(b, c)
	_ = g.SetOutput(c)

	allocs := testing.AllocsPerRun(1000, func() {
		_ = g.MarkDirty(a)
		stats, err := g.Evaluate()
		if err != nil || stats.NodesCooked != 3 {
			t.Fatal("unexpected eval failure")
		}
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkRenderGraphEvaluateClean(b *testing.B) {
	var g RenderGraph
	g.Reset()
	prev, _ := g.AddNode(NodeTOP)
	for i := 0; i < 15; i++ {
		next, _ := g.AddNode(NodeCompute)
		_ = g.Connect(prev, next)
		prev = next
	}
	_ = g.SetOutput(prev)
	_, _ = g.Evaluate()

	b.ReportAllocs()
	for b.Loop() {
		stats, err := g.Evaluate()
		if err != nil || stats.NodesCooked != 0 {
			b.Fatal("expected zero clean cooks")
		}
	}
}

func BenchmarkRenderGraphEvaluateDirty(b *testing.B) {
	var g RenderGraph
	g.Reset()
	root, _ := g.AddNode(NodeTOP)
	prev := root
	for i := 0; i < 15; i++ {
		next, _ := g.AddNode(NodeCompute)
		_ = g.Connect(prev, next)
		prev = next
	}
	_ = g.SetOutput(prev)

	b.ReportAllocs()
	for b.Loop() {
		_ = g.MarkDirty(root)
		stats, err := g.Evaluate()
		if err != nil || stats.NodesCooked != 16 {
			b.Fatal("expected 16 dirty cooks")
		}
	}
}

func TestGraphBoundsAndKindValidation(t *testing.T) {
	var g RenderGraph
	g.Reset()
	if _, err := g.AddNode(NodeKind(0)); !errors.Is(err, ErrInvalidNodeKind) {
		t.Fatalf("expected ErrInvalidNodeKind, got %v", err)
	}
	a, err := g.AddNode(NodeTOP)
	if err != nil {
		t.Fatal(err)
	}
	// Corrupted input index must return ErrInvalidNode, never panic.
	g.Nodes[a].Inputs[0] = MaxNodes + 5
	g.Nodes[a].InputCount = 1
	_ = g.SetOutput(a)
	if _, err := g.Evaluate(); !errors.Is(err, ErrInvalidNode) {
		t.Fatalf("expected ErrInvalidNode for corrupted input index, got %v", err)
	}

	var nilGraph *RenderGraph
	if _, err := nilGraph.Evaluate(); !errors.Is(err, ErrInvalidNode) {
		t.Fatalf("nil Evaluate = %v, want ErrInvalidNode", err)
	}
}

func TestGenerationWrapPreservesDirtyPropagation(t *testing.T) {
	var g RenderGraph
	g.Reset()
	src, _ := g.AddNode(NodeTOP)
	sink, _ := g.AddNode(NodeCompute)
	_ = g.Connect(src, sink)
	_ = g.SetOutput(sink)
	g.FrameGen = ^uint64(0) - 1
	_, _ = g.Evaluate()
	_ = g.MarkDirty(src)
	if stats, err := g.Evaluate(); err != nil || stats.NodesCooked != 2 || stats.FrameGen != 1 {
		t.Fatalf("dirty source must recook sink across generation wrap: %+v, %v", stats, err)
	}
	if stats, err := g.Evaluate(); err != nil || stats.NodesCooked != 0 {
		t.Fatalf("clean graph cooked again: %+v, %v", stats, err)
	}
}
