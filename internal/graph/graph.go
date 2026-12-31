package graph

import "errors"

const (
	// MaxNodes bounds the fixed-size noscan node table.
	MaxNodes = 256
	// MaxInputs bounds upstream inputs per node without heap slices.
	MaxInputs = 8
	// InvalidNode represents an unset node reference.
	InvalidNode NodeID = ^uint32(0)
)

// NodeID uniquely indexes a node slot inside RenderGraph.
type NodeID = uint32

// NodeKind classifies RenderGraph nodes across TOP, CHOP, and Compute domains.
type NodeKind uint8

const (
	NodeTOP NodeKind = iota + 1
	NodeCHOP
	NodeCompute
)

var (
	ErrGraphFull       = errors.New("graph: node capacity exceeded")
	ErrInvalidNode     = errors.New("graph: invalid node id")
	ErrInvalidNodeKind = errors.New("graph: invalid node kind")
	ErrTooManyInputs   = errors.New("graph: node input limit exceeded")
	ErrCycleDetected   = errors.New("graph: cycle detected")
)

// Node is a pointer-free (noscan) value descriptor for a single render graph node.
type Node struct {
	ID          NodeID
	Kind        NodeKind
	Dirty       uint8
	Active      uint8
	InputCount  uint8
	_           uint8
	LastCookGen uint64
	CookCount   uint64
	Inputs      [MaxInputs]NodeID
}

// CookStats summarizes a single pull-based evaluation pass without heap allocations.
type CookStats struct {
	FrameGen     uint64
	NodesVisited uint32
	NodesCooked  uint32
}

// RenderGraph is a pointer-free (noscan) pull-based lazy cooking DAG.
// Unreferenced branches and clean nodes perform zero work per frame.
type RenderGraph struct {
	FrameGen   uint64
	NodeCount  uint32
	OutputNode NodeID
	Nodes      [MaxNodes]Node
	visitGen   [MaxNodes]uint64
	inStackGen [MaxNodes]uint64
	stackID    [MaxNodes]NodeID
	stackChild [MaxNodes]uint8
}

// Reset initializes a RenderGraph to an empty state without allocations.
func (g *RenderGraph) Reset() {
	if g == nil {
		return
	}
	*g = RenderGraph{OutputNode: InvalidNode}
}

// AddNode allocates the next node slot in the fixed table and marks it dirty.
func (g *RenderGraph) AddNode(kind NodeKind) (NodeID, error) {
	if g == nil {
		return InvalidNode, ErrInvalidNode
	}
	switch kind {
	case NodeTOP, NodeCHOP, NodeCompute:
	default:
		return InvalidNode, ErrInvalidNodeKind
	}
	if g.NodeCount >= MaxNodes {
		return InvalidNode, ErrGraphFull
	}
	id := g.NodeCount
	g.NodeCount++
	g.Nodes[id] = Node{
		ID:     id,
		Kind:   kind,
		Dirty:  1,
		Active: 1,
	}
	return id, nil
}

// Connect wires src -> dst (dst pulls from src) and marks dst dirty.
func (g *RenderGraph) Connect(src, dst NodeID) error {
	if g == nil {
		return ErrInvalidNode
	}
	if src >= g.NodeCount || dst >= g.NodeCount || g.Nodes[src].Active == 0 || g.Nodes[dst].Active == 0 {
		return ErrInvalidNode
	}
	if src == dst {
		return ErrCycleDetected
	}
	n := &g.Nodes[dst]
	for i := uint8(0); i < n.InputCount; i++ {
		if n.Inputs[i] == src {
			return nil
		}
	}
	if int(n.InputCount) >= MaxInputs {
		return ErrTooManyInputs
	}
	n.Inputs[n.InputCount] = src
	n.InputCount++
	n.Dirty = 1
	return nil
}

// SetOutput designates the root sink pulled each frame.
func (g *RenderGraph) SetOutput(id NodeID) error {
	if g == nil {
		return ErrInvalidNode
	}
	if id != InvalidNode && (id >= g.NodeCount || g.Nodes[id].Active == 0) {
		return ErrInvalidNode
	}
	g.OutputNode = id
	return nil
}

// MarkDirty marks a node as needing re-cook on the next pull evaluation.
func (g *RenderGraph) MarkDirty(id NodeID) error {
	if g == nil {
		return ErrInvalidNode
	}
	if id >= g.NodeCount || g.Nodes[id].Active == 0 {
		return ErrInvalidNode
	}
	g.Nodes[id].Dirty = 1
	return nil
}

// Evaluate pulls from OutputNode using iterative post-order DFS and generation stamping.
// Only nodes reachable from OutputNode that are dirty or have a dirty/newer upstream cook.
func (g *RenderGraph) Evaluate() (CookStats, error) {
	if g == nil {
		return CookStats{}, ErrInvalidNode
	}
	if g.FrameGen == ^uint64(0) {
		g.visitGen = [MaxNodes]uint64{}
		g.inStackGen = [MaxNodes]uint64{}
		// Cook timestamps from the old epoch cannot be compared to the new
		// generation. Invalidate cached results, but still pull only reachable nodes.
		for i := uint32(0); i < g.NodeCount; i++ {
			g.Nodes[i].LastCookGen = 0
			g.Nodes[i].Dirty = 1
		}
		g.FrameGen = 0
	}
	g.FrameGen++
	gen := g.FrameGen
	if g.OutputNode == InvalidNode || g.OutputNode >= g.NodeCount || g.Nodes[g.OutputNode].Active == 0 {
		return CookStats{FrameGen: gen}, nil
	}

	var stats CookStats
	stats.FrameGen = gen

	sp := 0
	g.stackID[0] = g.OutputNode
	g.stackChild[0] = 0
	g.inStackGen[g.OutputNode] = gen
	sp = 1

	for sp > 0 {
		top := sp - 1
		id := g.stackID[top]
		n := &g.Nodes[id]
		childIdx := g.stackChild[top]

		if childIdx < n.InputCount {
			g.stackChild[top] = childIdx + 1
			inID := n.Inputs[childIdx]
			if inID >= g.NodeCount || g.Nodes[inID].Active == 0 {
				for i := 0; i < sp; i++ {
					g.inStackGen[g.stackID[i]] = 0
				}
				return stats, ErrInvalidNode
			}
			if g.inStackGen[inID] == gen {
				for i := 0; i < sp; i++ {
					g.inStackGen[g.stackID[i]] = 0
				}
				return stats, ErrCycleDetected
			}
			if g.visitGen[inID] != gen {
				g.stackID[sp] = inID
				g.stackChild[sp] = 0
				g.inStackGen[inID] = gen
				sp++
			}
			continue
		}

		// Post-order: all inputs have already been evaluated for this FrameGen.
		g.inStackGen[id] = 0
		g.visitGen[id] = gen
		stats.NodesVisited++

		needsCook := n.Dirty != 0
		if !needsCook {
			for i := uint8(0); i < n.InputCount; i++ {
				inNode := &g.Nodes[n.Inputs[i]]
				if inNode.LastCookGen > n.LastCookGen {
					needsCook = true
					break
				}
			}
		}

		if needsCook {
			n.Dirty = 0
			n.LastCookGen = gen
			n.CookCount++
			stats.NodesCooked++
		}
		sp--
	}

	return stats, nil
}
