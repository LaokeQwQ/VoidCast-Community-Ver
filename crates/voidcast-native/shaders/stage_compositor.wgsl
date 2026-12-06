// VoidCast Studio — Unified Procedural Generator & Multi-Layer Stage Compositor (WGSL)
// Targets Bgra8Unorm directly (wgpu writes BGRA byte order into the texture for zero-swap GPUI RenderImage).

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

// Stage palette (linear-friendly sRGB values tuned for dark studio contrast)
const COL_OBSIDIAN: vec3<f32>   = vec3<f32>(0.045, 0.045, 0.052);
const COL_TERRACOTTA: vec3<f32> = vec3<f32>(0.851, 0.467, 0.341); // #d97757
const COL_ICE_BLUE: vec3<f32>   = vec3<f32>(0.416, 0.608, 0.800); // #6a9bcc
const COL_SAGE: vec3<f32>       = vec3<f32>(0.471, 0.549, 0.365); // #788c5d
const COL_BONE: vec3<f32>       = vec3<f32>(0.980, 0.976, 0.961); // #faf9f5

struct LayerUniform {
    // x = active (0/1), y = shader (0..5), z = blend (0..5), w = bus (0..2)
    flags_u: vec4<u32>,
    // x = opacity, y = scale, z = offset_x, w = offset_y
    xform_a: vec4<f32>,
    // x = rotation_rad, y = playhead, z = bypassed (0/1), w = reserved
    xform_b: vec4<f32>,
}

struct StageUniforms {
    // x = time_sec, y = beat_phase, z = fft_low, w = fft_mid
    time_fft: vec4<f32>,
    // x = fft_high, y = master_opacity, z = crossfader, w = transition_mix
    mix_ctrl: vec4<f32>,
    // x = blackout (0/1), y = global_bypass (0/1), z = preview_active (0/1), w = preview_shader (0..5)
    flags: vec4<u32>,
    // x = chroma_enabled (0/1), y = chroma_sat, z = rgb_shift_enabled (0/1), w = rgb_shift_px
    fx_a: vec4<f32>,
    // x = vignette_enabled (0/1), y = vignette_radius, z = strobe_enabled (0/1), w = strobe_rate
    fx_b: vec4<f32>,
    // x = width, y = height, z = inv_width, w = inv_height
    resolution: vec4<f32>,
    layers: array<LayerUniform, 4>,
}

@group(0) @binding(0)
var<uniform> u: StageUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var out: VsOut;
    // Fullscreen triangle: UV (0,0) = top-left, (1,1) = bottom-right.
    let x = f32(i32(vid & 1u) * 4 - 1);
    let y = f32(i32(vid >> 1u) * 4 - 1);
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

fn hash21(p: vec2<f32>) -> f32 {
    let p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    let d = dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * d);
}

fn aspect_vec() -> f32 {
    return u.resolution.x * u.resolution.w;
}

fn to_centered_aspect(uv: vec2<f32>) -> vec2<f32> {
    return vec2<f32>((uv.x - 0.5) * aspect_vec(), uv.y - 0.5);
}

// 0: AudioFft — Polar/radial audio-reactive spectrum petals + concentric resonance rings
fn shader_audio_fft(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let r = length(p);
    let angle = atan2(p.y, p.x);

    let beat_env = pow(1.0 - fract(beat), 2.2);
    let bass = clamp(low + beat_env * 0.35, 0.0, 1.5);
    let mids = clamp(mid, 0.0, 1.5);
    let highs = clamp(high, 0.0, 1.5);

    // Subtle dark studio gradient floor
    var col = COL_OBSIDIAN * (1.0 - smoothstep(0.15, 0.9, r) * 0.45);

    // Inner bass core aura
    let core_r = 0.13 + bass * 0.06;
    let core_glow = exp(-abs(r - core_r) * 28.0) * 1.15 + exp(-r * 6.5) * (0.28 + bass * 0.3);
    col += COL_TERRACOTTA * core_glow;

    // 24 polar audio spectrum petals
    let petals = 24.0;
    let spin_a = angle + t * 0.35;
    let sector = floor(((spin_a + PI) / TAU) * petals);
    let local_a = fract(((spin_a + PI) / TAU) * petals) - 0.5;
    let bar_mask = smoothstep(0.42, 0.12, abs(local_a));

    let spec = 0.5
        + 0.28 * sin(sector * 1.7 + t * 3.4)
        + 0.22 * cos(sector * 3.1 - t * 2.1);
    let amp = (0.12 + 0.19 * spec) * (0.65 + mids * 0.65 + highs * 0.35);
    let inner_edge = core_r + 0.035;
    let outer_edge = inner_edge + amp;

    let radial_band = smoothstep(inner_edge - 0.01, inner_edge + 0.008, r)
        * (1.0 - smoothstep(outer_edge - 0.015, outer_edge + 0.012, r));
    let petal_energy = radial_band * bar_mask;

    let petal_grad = clamp((r - inner_edge) / max(amp, 0.001), 0.0, 1.0);
    let petal_col = mix(COL_TERRACOTTA, COL_ICE_BLUE, smoothstep(0.15, 0.85, petal_grad));
    col += petal_col * petal_energy * 1.25;

    // Specular tip caps
    let tip_ring = exp(-abs(r - outer_edge) * 70.0) * bar_mask * (0.5 + highs * 0.7);
    col += COL_BONE * tip_ring;

    // Concentric luminous resonance rings
    let ring1 = exp(-abs(r - (0.34 + 0.02 * sin(t * 2.0))) * 65.0) * 0.45;
    let ring2 = exp(-abs(r - (0.43 + 0.015 * beat_env)) * 80.0) * (0.35 + highs * 0.4);
    col += COL_ICE_BLUE * ring1 + mix(COL_TERRACOTTA, COL_BONE, 0.5) * ring2;

    // Dark stage vignette
    let vig = 1.0 - smoothstep(0.45, 0.95, r) * 0.55;
    return clamp(col * vig, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn beam_cone(p: vec2<f32>, apex: vec2<f32>, dir_angle: f32, half_width: f32, intensity: f32) -> f32 {
    let d = p - apex;
    let dir = vec2<f32>(cos(dir_angle), sin(dir_angle));
    let perp = vec2<f32>(-dir.y, dir.x);
    let along = dot(d, dir);
    if (along <= 0.0) {
        return 0.0;
    }
    let across = abs(dot(d, perp));
    let spread = 0.012 + along * half_width;
    let core = exp(-(across / spread) * 2.6);
    let haze = exp(-(across / (spread * 2.8)) * 1.3) * 0.38;
    let atten = exp(-along * 0.72);
    return (core + haze) * atten * intensity;
}

// 1: PrismBeams — Volumetric stage laser cones & optical caustics
fn shader_prism_beams(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let beat_env = pow(1.0 - fract(beat), 2.5);
    var col = COL_OBSIDIAN * (0.7 + 0.3 * (1.0 - uv.y));

    let apex_l = vec2<f32>(-0.42, -0.58);
    let apex_r = vec2<f32>(0.42, -0.58);
    let apex_c = vec2<f32>(0.0, -0.60);

    let sweep_a = 1.22 + 0.38 * sin(t * 0.85);
    let sweep_b = 1.92 - 0.38 * sin(t * 0.85 + 0.7);
    let sweep_c = 1.57 + 0.25 * cos(t * 1.15);

    let b1 = beam_cone(p, apex_l, sweep_a, 0.14 + low * 0.04, 0.95);
    let b2 = beam_cone(p, apex_r, sweep_b, 0.14 + mid * 0.04, 0.95);
    let b3 = beam_cone(p, apex_c, sweep_c, 0.09 + high * 0.03, 0.85 + beat_env * 0.4);
    let b4 = beam_cone(p, apex_l, sweep_a + 0.24, 0.055, 0.65);
    let b5 = beam_cone(p, apex_r, sweep_b - 0.24, 0.055, 0.65);

    col += COL_TERRACOTTA * (b1 * 0.95 + b4 * 0.7);
    col += COL_ICE_BLUE * (b2 * 0.95 + b5 * 0.7);
    col += COL_BONE * (b3 * 0.55 + pow(b1 * b2, 0.75) * 1.35);

    // Refracted optical caustic horizon shimmer
    let caustic = sin(p.x * 14.0 + t * 2.2) * cos(p.y * 10.0 - t * 1.6);
    let caustic_band = exp(-abs(p.y - 0.18) * 9.0) * max(caustic, 0.0);
    col += mix(COL_TERRACOTTA, COL_ICE_BLUE, 0.5 + 0.5 * sin(t + p.x * 3.0)) * caustic_band * 0.42;

    // Sharp specular laser filaments
    let fil1 = exp(-abs(p.x - (p.y + 0.58) * cos(sweep_a) / max(sin(sweep_a), 0.2) + 0.42) * 110.0);
    let fil2 = exp(-abs(p.x - (p.y + 0.58) * cos(sweep_b) / max(sin(sweep_b), 0.2) - 0.42) * 110.0);
    col += COL_BONE * (fil1 + fil2) * (0.28 + beat_env * 0.35);

    return clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn glitch_wave_intensity(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32) -> f32 {
    let y = uv.y;
    let slice = floor(y * 26.0);
    let slice_rnd = hash21(vec2<f32>(slice, floor(t * 8.0)));
    let glitch_shift = select(0.0, (slice_rnd - 0.5) * 0.09, slice_rnd > 0.84);
    let x = uv.x + glitch_shift;

    let w1 = sin(x * 10.0 + t * 3.2 + sin(y * 8.0 - t * 2.0) * 1.4);
    let w2 = sin(x * 23.0 - t * 4.5 + y * 15.0);
    let crest = exp(-abs(y - 0.5 - 0.18 * w1 - 0.06 * w2 * (0.5 + mid)) * (26.0 - low * 6.0));
    let crest2 = exp(-abs(y - 0.5 + 0.14 * cos(x * 8.0 - t * 2.7)) * 34.0) * 0.65;
    let pulse = 0.75 + 0.35 * pow(1.0 - fract(beat), 2.0);
    return (crest + crest2) * pulse;
}

// 2: GlitchWave — Cybernetic chromatic interference waves + LED scanlines
fn shader_glitch_wave(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let disp = 0.008 + 0.012 * high + 0.006 * pow(1.0 - fract(beat), 3.0);
    let r_val = glitch_wave_intensity(uv + vec2<f32>(disp, 0.0), t, beat, low, mid);
    let g_val = glitch_wave_intensity(uv, t, beat, low, mid);
    let b_val = glitch_wave_intensity(uv - vec2<f32>(disp, 0.0), t, beat, low, mid);

    var col = COL_OBSIDIAN;
    col += vec3<f32>(r_val * 0.95, g_val * 0.55, b_val * 0.42) * COL_TERRACOTTA * 1.15;
    col += vec3<f32>(r_val * 0.35, g_val * 0.72, b_val * 1.05) * COL_ICE_BLUE * 1.15;
    col += COL_BONE * pow(g_val, 2.5) * 0.55;

    // Fine CRT / LED wall scanline cadence
    let scan = 0.84 + 0.16 * sin(uv.y * u.resolution.y * PI * 0.95);
    // Subtle digital accent bars
    let slice_id = floor(uv.y * 18.0);
    let accent = hash21(vec2<f32>(slice_id, floor(t * 6.0)));
    if (accent > 0.92 && abs(uv.y - 0.5) < 0.32) {
        col += COL_ICE_BLUE * 0.18;
    }
    return clamp(col * scan, vec3<f32>(0.0), vec3<f32>(1.0));
}

// 3: PulseScan — Precision angular radar beam sweep + polar grid + beat shockwave
fn shader_pulse_scan(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let r = length(p);
    let angle = atan2(p.y, p.x);

    var col = COL_OBSIDIAN;

    // Polar range rings
    let ring_dist = abs(fract(r * 7.0) - 0.5) / 7.0;
    let rings = exp(-ring_dist * 170.0) * smoothstep(0.62, 0.08, r);
    col += COL_ICE_BLUE * rings * 0.42;

    // Precision orthogonal crosshairs
    let cross_x = exp(-abs(p.x) * 240.0) * smoothstep(0.55, 0.05, r);
    let cross_y = exp(-abs(p.y) * 240.0) * smoothstep(0.55, 0.05, r);
    col += COL_ICE_BLUE * (cross_x + cross_y) * 0.25;

    // Angular sweep with exponential trailing fade
    let sweep = fract(t * 0.45) * TAU - PI;
    let delta = fract((sweep - angle) / TAU);
    let trail = pow(1.0 - delta, 5.5) * smoothstep(0.58, 0.02, r);
    let beam_edge = exp(-delta * 60.0) * smoothstep(0.58, 0.02, r);
    col += COL_ICE_BLUE * trail * (0.65 + mid * 0.4);
    col += COL_BONE * beam_edge * 0.85;

    // Beat-reactive expanding shockwave ring
    let shock_r = fract(beat) * 0.58;
    let shock_fade = 1.0 - fract(beat);
    let shock = exp(-abs(r - shock_r) * 75.0) * shock_fade;
    col += COL_TERRACOTTA * shock * (1.1 + low * 0.5);

    // Target blips revealed by radar trail
    let blip1 = exp(-length(p - vec2<f32>(0.18, -0.11)) * 45.0) * (0.4 + 0.6 * trail);
    let blip2 = exp(-length(p - vec2<f32>(-0.24, 0.15)) * 45.0) * (0.4 + 0.6 * trail);
    col += COL_TERRACOTTA * (blip1 + blip2) * (0.9 + high * 0.5);

    // Center hub
    col += COL_BONE * exp(-r * 65.0) * 0.8;

    return clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
}

// 4: TestBars — Authentic broadcast 4K calibration test card (SMPTE/EBU + circle + crosshairs + ramp)
fn shader_test_bars(uv: vec2<f32>, t: f32) -> vec3<f32> {
    var col = vec3<f32>(0.0);

    // 7 SMPTE/EBU top bars
    let bar_idx = clamp(i32(floor(uv.x * 7.0)), 0, 6);
    var top_bar = vec3<f32>(0.75);
    if (bar_idx == 1) { top_bar = vec3<f32>(0.75, 0.75, 0.0); }
    else if (bar_idx == 2) { top_bar = vec3<f32>(0.0, 0.75, 0.75); }
    else if (bar_idx == 3) { top_bar = vec3<f32>(0.0, 0.75, 0.0); }
    else if (bar_idx == 4) { top_bar = vec3<f32>(0.75, 0.0, 0.75); }
    else if (bar_idx == 5) { top_bar = vec3<f32>(0.75, 0.0, 0.0); }
    else if (bar_idx == 6) { top_bar = vec3<f32>(0.0, 0.0, 0.75); }

    // Middle castellation bars
    var mid_bar = vec3<f32>(0.08);
    if (bar_idx == 0) { mid_bar = vec3<f32>(0.0, 0.0, 0.75); }
    else if (bar_idx == 2) { mid_bar = vec3<f32>(0.75, 0.0, 0.75); }
    else if (bar_idx == 4) { mid_bar = vec3<f32>(0.0, 0.75, 0.75); }
    else if (bar_idx == 6) { mid_bar = vec3<f32>(0.75); }

    if (uv.y < 0.67) {
        col = top_bar;
    } else if (uv.y < 0.75) {
        col = mid_bar;
    } else {
        // Bottom calibration ramp + PLUGE
        if (uv.x < 0.25) {
            col = vec3<f32>(0.04, 0.16, 0.30); // -I
        } else if (uv.x < 0.50) {
            col = vec3<f32>(0.95); // 100% White
        } else if (uv.x < 0.75) {
            let ramp = (uv.x - 0.50) * 4.0;
            col = vec3<f32>(ramp);
        } else {
            // PLUGE step blocks
            let sub = (uv.x - 0.75) * 4.0;
            if (sub < 0.33) { col = vec3<f32>(0.02); }
            else if (sub < 0.66) { col = vec3<f32>(0.075); }
            else { col = vec3<f32>(0.14); }
        }
    }

    // Center aspect-ratio calibration circle + crosshairs + diagonals
    let p = to_centered_aspect(uv);
    let r = length(p);
    let circle_ring = 1.0 - smoothstep(0.002, 0.009, abs(r - 0.32));
    let inner_circle = 1.0 - smoothstep(0.0015, 0.006, abs(r - 0.16));
    let cross_h = (1.0 - smoothstep(0.0015, 0.005, abs(p.y))) * step(abs(p.x), 0.42);
    let cross_v = (1.0 - smoothstep(0.0015, 0.005, abs(p.x))) * step(abs(p.y), 0.42);
    let diag1 = (1.0 - smoothstep(0.0015, 0.006, abs(p.x - p.y) * 0.7071)) * step(r, 0.32);
    let diag2 = (1.0 - smoothstep(0.0015, 0.006, abs(p.x + p.y) * 0.7071)) * step(r, 0.32);

    let overlay = clamp(circle_ring + inner_circle * 0.7 + cross_h + cross_v + (diag1 + diag2) * 0.55, 0.0, 1.0);
    col = mix(col, COL_BONE, overlay * 0.85);

    // Live sync beacon in center hub (proves frame clock is live)
    let pulse = 0.5 + 0.5 * sin(t * 5.0);
    let dot_mask = 1.0 - smoothstep(0.015, 0.024, r);
    col = mix(col, mix(COL_TERRACOTTA, COL_BONE, pulse), dot_mask);

    return clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
}

// 5: StageGrid — 3D perspective synth/laser horizon wireframe grid + pulsing nodes
fn shader_stage_grid(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let horizon = 0.40;
    let p = to_centered_aspect(uv);
    let beat_env = pow(1.0 - fract(beat), 2.2);

    if (uv.y <= horizon) {
        // Sky gradient + luminous horizon glow + geometric sun disc
        let sky_t = clamp((horizon - uv.y) / horizon, 0.0, 1.0);
        var sky = mix(COL_TERRACOTTA * 0.42, COL_OBSIDIAN, pow(sky_t, 0.55));
        let sun_p = vec2<f32>(p.x, uv.y - (horizon - 0.11));
        let sun_r = length(sun_p);
        let sun_mask = 1.0 - smoothstep(0.115, 0.125, sun_r);
        let sun_stripes = smoothstep(-0.15, 0.35, sin(uv.y * 120.0 - t * 2.0));
        let sun_col = mix(COL_TERRACOTTA, COL_BONE, 0.35 + beat_env * 0.3);
        sky = mix(sky, sun_col, sun_mask * mix(0.85, 1.0, sun_stripes));
        // Horizon glow line
        let h_glow = exp(-abs(uv.y - horizon) * 65.0) * (0.9 + low * 0.5);
        sky += mix(COL_TERRACOTTA, COL_ICE_BLUE, 0.35) * h_glow;
        return clamp(sky, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // 3D perspective ground plane
    let depth = max(uv.y - horizon, 0.006);
    let gx = (p.x / depth) * 0.65;
    let gz = (0.34 / depth) + t * 1.65;

    let fx = abs(fract(gx) - 0.5);
    let fz = abs(fract(gz) - 0.5);

    // Anti-aliased line thickness scaled with depth
    let lw_x = 0.022 + 0.015 * (1.0 - smoothstep(0.0, 0.35, depth));
    let lw_z = 0.028 + 0.02 * (1.0 - smoothstep(0.0, 0.35, depth));
    let line_x = 1.0 - smoothstep(lw_x, lw_x + 0.035, fx);
    let line_z = 1.0 - smoothstep(lw_z, lw_z + 0.045, fz);
    let grid = max(line_x, line_z);

    let fog = smoothstep(0.006, 0.24, depth);
    var col = COL_OBSIDIAN;

    // Grid wire illumination
    let wire_col = mix(COL_ICE_BLUE, COL_TERRACOTTA, clamp(0.25 + mid * 0.35, 0.0, 1.0));
    col += wire_col * grid * fog * (0.85 + 0.25 * beat_env);

    // Glowing intersection nodes
    let node_dist = length(vec2<f32>(fx, fz));
    let node_glow = exp(-node_dist * 14.0) * fog * (0.45 + high * 0.6 + beat_env * 0.55);
    col += COL_BONE * node_glow;

    // Horizon seam bloom
    let seam = exp(-depth * 42.0) * (0.85 + low * 0.45);
    col += COL_TERRACOTTA * seam;

    return clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn eval_shader(shader_id: u32, uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    switch shader_id {
        case 0u: { return shader_audio_fft(uv, t, beat, low, mid, high); }
        case 1u: { return shader_prism_beams(uv, t, beat, low, mid, high); }
        case 2u: { return shader_glitch_wave(uv, t, beat, low, mid, high); }
        case 3u: { return shader_pulse_scan(uv, t, beat, low, mid, high); }
        case 4u: { return shader_test_bars(uv, t); }
        case 5u: { return shader_stage_grid(uv, t, beat, low, mid, high); }
        default: { return shader_audio_fft(uv, t, beat, low, mid, high); }
    }
}

fn apply_blend(dst: vec3<f32>, src: vec3<f32>, alpha: f32, mode: u32) -> vec3<f32> {
    let a = clamp(alpha, 0.0, 1.0);
    switch mode {
        case 0u: {
            // Alpha
            return mix(dst, src, a);
        }
        case 1u: {
            // Add
            return clamp(dst + src * a, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 2u: {
            // Screen
            let screened = vec3<f32>(1.0) - (vec3<f32>(1.0) - dst) * (vec3<f32>(1.0) - src);
            return mix(dst, screened, a);
        }
        case 3u: {
            // Multiply
            return mix(dst, dst * src, a);
        }
        case 4u: {
            // Add50
            return clamp(dst + src * (0.5 * a), vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 5u: {
            // LumaKey
            let luma = dot(src, vec3<f32>(0.2126, 0.7152, 0.0722));
            let key = smoothstep(0.12, 0.35, luma);
            return mix(dst, src, a * key);
        }
        default: {
            return mix(dst, src, a);
        }
    }
}

fn transform_layer_uv(uv: vec2<f32>, layer: LayerUniform) -> vec2<f32> {
    let scale = max(layer.xform_a.y, 0.05);
    let offset = vec2<f32>(layer.xform_a.z, layer.xform_a.w);
    let rot = layer.xform_b.x;
    let aspect = aspect_vec();

    var p = uv - vec2<f32>(0.5, 0.5) - offset;
    p.x *= aspect;

    let c = cos(-rot);
    let s = sin(-rot);
    let rotated = vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c) / scale;

    return vec2<f32>(rotated.x / aspect + 0.5, rotated.y + 0.5);
}

fn eval_composite(uv: vec2<f32>) -> vec3<f32> {
    let t = u.time_fft.x;
    let beat = u.time_fft.y;
    let low = u.time_fft.z;
    let mid = u.time_fft.w;
    let high = u.mix_ctrl.x;
    let crossfader = clamp(u.mix_ctrl.z, 0.0, 1.0);

    // Bottom-up compositing starting from pure black stage canvas
    var canvas = vec3<f32>(0.0, 0.0, 0.0);

    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let layer = u.layers[i];
        if (layer.flags_u.x == 0u || layer.xform_b.z > 0.5) {
            continue;
        }
        let luv = transform_layer_uv(uv, layer);
        // Smooth edge clip when transformed outside [0, 1]
        let edge_x = smoothstep(0.0, 0.008, luv.x) * (1.0 - smoothstep(0.992, 1.0, luv.x));
        let edge_y = smoothstep(0.0, 0.008, luv.y) * (1.0 - smoothstep(0.992, 1.0, luv.y));
        let bounds_mask = edge_x * edge_y;
        if (bounds_mask <= 0.0001) {
            continue;
        }

        var bus_weight = 1.0;
        if (layer.flags_u.w == 1u) {
            bus_weight = 1.0 - crossfader;
        } else if (layer.flags_u.w == 2u) {
            bus_weight = crossfader;
        }

        let eff_alpha = clamp(layer.xform_a.x, 0.0, 1.0) * bus_weight * bounds_mask;
        if (eff_alpha <= 0.0001) {
            continue;
        }

        let layer_time = t + layer.xform_b.y * 4.0;
        let src = eval_shader(layer.flags_u.y, luv, layer_time, beat, low, mid, high);
        canvas = apply_blend(canvas, src, eff_alpha, layer.flags_u.z);
    }

    // Optional TAKE smoothstep transition toward preview_shader
    let t_mix = clamp(u.mix_ctrl.w, 0.0, 1.0);
    if (u.flags.z != 0u && t_mix > 0.0001) {
        let prev_col = eval_shader(u.flags.w, uv, t, beat, low, mid, high);
        let s = smoothstep(0.0, 1.0, t_mix);
        canvas = mix(canvas, prev_col, s);
    }

    return canvas;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (u.flags.x != 0u) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    var col = eval_composite(in.uv);

    // Post-FX chain (skipped when global_bypass is active)
    if (u.flags.y == 0u) {
        // RGB Shift (real multi-tap chromatic offset)
        if (u.fx_a.z > 0.5 && u.fx_a.w > 0.001) {
            let dx = u.fx_a.w * u.resolution.z;
            let r_tap = eval_composite(in.uv + vec2<f32>(dx, 0.0)).r;
            let b_tap = eval_composite(in.uv - vec2<f32>(dx, 0.0)).b;
            col = vec3<f32>(r_tap, col.g, b_tap);
        }

        // Chroma Grade (saturation + studio warmth)
        if (u.fx_a.x > 0.5) {
            let luma = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
            col = mix(vec3<f32>(luma), col, clamp(u.fx_a.y, 0.0, 3.0));
        }

        // Vignette (smooth radial falloff)
        if (u.fx_b.x > 0.5) {
            let d = length(in.uv - vec2<f32>(0.5, 0.5)) * 1.41421356;
            let rad = clamp(u.fx_b.y, 0.1, 2.0);
            let vig = 1.0 - smoothstep(rad * 0.45, rad * 1.15, d);
            col *= clamp(vig, 0.0, 1.0);
        }

        // Strobe (beat/rate-gated flash)
        if (u.fx_b.z > 0.5) {
            let rate = max(u.fx_b.w, 1.0);
            let duty = fract(u.time_fft.x * rate);
            if (duty < 0.18) {
                let flash = 1.0 - (duty / 0.18);
                col = mix(col, vec3<f32>(1.0), flash * 0.85);
            }
        }
    }

    col *= clamp(u.mix_ctrl.y, 0.0, 1.0);
    return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
