// VoidCast Studio — Unified Procedural Generator & Multi-Layer Stage Compositor (WGSL)
// Targets Bgra8Unorm directly (wgpu writes BGRA byte order into the texture for zero-swap GPUI RenderImage).
// 12 Concert-Grade Procedural Shaders + HDR Multi-Layer Blend + Post-FX + ACES Filmic Tone Mapping.

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

// 2026 Museum / Festival LED Wall Palette (linear-friendly HDR space)
const COL_VOID: vec3<f32>     = vec3<f32>(0.006, 0.007, 0.012); // Deep obsidian (~#030306)
const COL_SLATE: vec3<f32>    = vec3<f32>(0.022, 0.028, 0.044); // Architectural slate
const COL_COBALT: vec3<f32>   = vec3<f32>(0.075, 0.420, 0.960); // Deep luminous cobalt
const COL_CYAN: vec3<f32>     = vec3<f32>(0.220, 0.741, 0.973); // Electric ice-cyan (#38bdf8)
const COL_ICE_BLUE: vec3<f32> = vec3<f32>(0.416, 0.608, 0.800); // Studio ice-blue (#6a9bcc)
const COL_AMBER: vec3<f32>    = vec3<f32>(0.976, 0.451, 0.086); // Architectural amber (#f97316)
const COL_TERRA: vec3<f32>    = vec3<f32>(0.851, 0.467, 0.341); // Refined terracotta (#d97757)
const COL_VIOLET: vec3<f32>   = vec3<f32>(0.480, 0.220, 0.960); // Specular violet
const COL_EMERALD: vec3<f32>  = vec3<f32>(0.080, 0.840, 0.560); // Crisp emerald accent
const COL_WHITE: vec3<f32>    = vec3<f32>(0.973, 0.980, 0.988); // Crisp electric white (#f8fafc)

struct LayerUniform {
    // x = active (0/1), y = shader (0..11), z = blend (0..5), w = bus (0..2)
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
    // x = blackout (0/1), y = global_bypass (0/1), z = preview_active (0/1), w = preview_shader (0..11)
    flags: vec4<u32>,
    // x = chroma_enabled (0/1), y = chroma_sat, z = rgb_shift_enabled (0/1), w = rgb_shift_px
    fx_a: vec4<f32>,
    // x = vignette_enabled (0/1), y = vignette_radius, z = strobe_enabled (0/1), w = strobe_rate
    fx_b: vec4<f32>,
    // x = kaleidoscope_segments (0=off), y = mirror_x (0/1), z = bloom_intensity, w = reserved
    fx_c: vec4<f32>,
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

// ---------- Core Math & Noise Helpers ----------

fn hash21(p: vec2<f32>) -> f32 {
    let p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    let d = dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * d);
}

fn noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

fn fbm2(p_in: vec2<f32>) -> f32 {
    var p = p_in;
    var val = 0.55 * noise2(p);
    p = vec2<f32>(p.x * 1.6 - p.y * 1.2, p.x * 1.2 + p.y * 1.6) + vec2<f32>(1.7, 9.2);
    val += 0.30 * noise2(p);
    return val * 1.15;
}

fn rot2(p: vec2<f32>, a: f32) -> vec2<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c);
}

fn aspect_vec() -> f32 {
    return u.resolution.x * u.resolution.w;
}

fn to_centered_aspect(uv: vec2<f32>) -> vec2<f32> {
    return vec2<f32>((uv.x - 0.5) * aspect_vec(), uv.y - 0.5);
}

fn px_scale() -> f32 {
    return max(u.resolution.w * 1.35, 0.0014);
}

fn sd_box3(p: vec3<f32>, b: vec3<f32>) -> f32 {
    let q = abs(p) - b;
    return length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0);
}

fn sd_segment2(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

fn sd_segment3(p: vec3<f32>, a: vec3<f32>, b: vec3<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let v = max(x, vec3<f32>(0.0));
    return clamp((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

// ---------- Shader 0: AudioFft — 3D Polar Acoustic Field + Crisp Micro-Bars + Obsidian Horizon ----------

fn shader_audio_fft(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let r = length(p);
    let angle = atan2(p.y, select(p.x, 1e-6, abs(p.x) < 1e-6 && abs(p.y) < 1e-6));
    let px = px_scale();

    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.4);
    let bass = clamp(low + beat_env * 0.38, 0.0, 1.6);
    let mids = clamp(mid, 0.0, 1.6);
    let highs = clamp(high, 0.0, 1.6);

    // Obsidian architectural studio backdrop + faint lower reflective horizon
    var col = COL_VOID;
    let horizon_band = exp(-abs(p.y - 0.32) * 18.0) * 0.18;
    col += COL_SLATE * horizon_band * (0.6 + 0.4 * exp(-abs(p.x) * 1.8));
    if (p.y > 0.32) {
        let floor_fade = exp(-(p.y - 0.32) * 6.0) * 0.16;
        col += COL_COBALT * floor_fade * (0.2 + 0.15 * sin(p.x * 24.0 + t));
    }

    // 3D Acoustic Core Sphere with grazing Fresnel rim
    let core_r = 0.115 + bass * 0.022;
    if (r < core_r) {
        let nr = r / core_r;
        let nz = sqrt(max(1.0 - nr * nr, 0.0));
        let fresnel = pow(max(1.0 - nz, 0.0), 3.2);
        let ripple = 0.5 + 0.5 * sin(r * 95.0 - t * 6.0 + angle * 3.0);
        col = mix(COL_VOID * 1.4, COL_SLATE, nz * 0.5);
        col += COL_CYAN * fresnel * (1.35 + beat_env * 0.8);
        col += COL_AMBER * pow(max(1.0 - nr, 0.0), 2.0) * (0.28 + bass * 0.35) * ripple;
    }
    // Crisp specular core rim ring
    let core_rim = 1.0 - smoothstep(0.0, px * 2.2, abs(r - core_r));
    col += mix(COL_CYAN, COL_WHITE, 0.65) * core_rim * (1.2 + beat_env * 0.6);

    // 64 Razor-Sharp Polar Spectrum Micro-Bars + Peak-Hold Ticks
    let bars = 64.0;
    let spin_a = angle + t * 0.22;
    let norm_a = fract((spin_a + PI) / TAU);
    let sector = floor(norm_a * bars);
    let local_a = fract(norm_a * bars) - 0.5;
    let bar_mask = 1.0 - smoothstep(0.16, 0.27, abs(local_a));

    let spec = 0.45
        + 0.30 * sin(sector * 0.9 + t * 4.2)
        + 0.25 * cos(sector * 2.3 - t * 2.7)
        + 0.18 * sin(sector * 4.7 + t * 6.1);
    let amp = (0.075 + 0.185 * clamp(spec, 0.05, 1.15)) * (0.62 + mids * 0.55 + highs * 0.32);

    let inner_edge = core_r + 0.028;
    let outer_edge = inner_edge + amp;

    // Micro-segmented radial ticks inside each bar for precision instrumentation look
    let radial_seg = smoothstep(0.12, 0.32, abs(fract((r - inner_edge) * 65.0) - 0.5));
    let bar_body = smoothstep(inner_edge - px, inner_edge + px, r)
        * (1.0 - smoothstep(outer_edge - px, outer_edge + px, r))
        * bar_mask
        * (0.72 + 0.28 * radial_seg);

    let grad = clamp((r - inner_edge) / max(amp, 0.001), 0.0, 1.0);
    let bar_col = mix(COL_COBALT, COL_CYAN, smoothstep(0.0, 0.7, grad));
    let bar_hot = mix(bar_col, COL_WHITE, smoothstep(0.75, 1.0, grad));
    col += bar_hot * bar_body * 1.45;

    // Subtle specular bloom halo around active bars
    let halo = exp(-abs(r - (inner_edge + amp * 0.65)) * 22.0) * bar_mask * 0.22;
    col += COL_COBALT * halo;

    // Floating crisp peak-hold ticks
    let peak_r = outer_edge + 0.022 + 0.015 * beat_env;
    let peak_tick = (1.0 - smoothstep(0.0, px * 1.8, abs(r - peak_r))) * bar_mask;
    col += mix(COL_AMBER, COL_WHITE, 0.45) * peak_tick * (1.1 + highs * 0.6);

    // Outer precision telemetry arcs
    let arc_a = smoothstep(0.0, 0.3, sin(angle * 4.0 - t * 0.8));
    let ring1 = (1.0 - smoothstep(0.0, px * 1.4, abs(r - 0.39))) * (0.28 + 0.72 * arc_a);
    let ring2 = 1.0 - smoothstep(0.0, px * 1.2, abs(r - 0.445));
    col += COL_ICE_BLUE * ring1 * 0.55 + COL_AMBER * ring2 * (0.25 + beat_env * 0.45);

    let vig = 1.0 - smoothstep(0.55, 1.1, r) * 0.55;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 1: PrismBeams — Concert Truss Volumetric Laser Matrix ----------

fn laser_ray(p: vec2<f32>, apex: vec2<f32>, dir_angle: f32, spread_rate: f32, intensity: f32, haze: f32) -> vec2<f32> {
    let d = p - apex;
    let dir = vec2<f32>(cos(dir_angle), sin(dir_angle));
    let perp = vec2<f32>(-dir.y, dir.x);
    let along = dot(d, dir);
    if (along <= 0.0) {
        return vec2<f32>(0.0, 0.0);
    }
    let across = abs(dot(d, perp));
    let cone_w = 0.004 + along * spread_rate;
    let core = exp(-across / 0.0032) * exp(-along * 0.42);
    let vol = exp(-across / cone_w) * exp(-along * 0.55) * (0.30 + 0.70 * haze);
    return vec2<f32>(core * intensity, vol * intensity);
}

fn shader_prism_beams(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);
    let px = px_scale();

    // Pitch-black venue air with subtle procedural hazer mist
    let haze = fbm2(p * 3.8 + vec2<f32>(t * 0.28, -t * 0.16));
    var col = COL_VOID + COL_SLATE * haze * 0.22 * smoothstep(-0.45, 0.45, p.y);

    // Upper architectural lighting truss silhouette
    if (p.y < -0.415) {
        let truss_bar = 1.0 - smoothstep(0.0, px * 2.0, abs(p.y + 0.435));
        let truss_diag = 1.0 - smoothstep(0.0, px * 1.8, abs(fract(p.x * 10.0) - 0.5) * 0.08);
        col += COL_SLATE * (0.4 + 0.6 * max(truss_bar, truss_diag)) * 0.45;
    }

    // 7 Volumetric Concert Laser Array Emitters
    let s1 = 1.5708 + 0.46 * sin(t * 0.75);
    let s2 = 1.5708 - 0.46 * sin(t * 0.75 + 0.35);
    let s3 = 1.5708 + 0.28 * cos(t * 1.10);

    let r0 = laser_ray(p, vec2<f32>(-0.56, -0.44), s1 - 0.22, 0.055, 1.05 + low * 0.3, haze);
    let r1 = laser_ray(p, vec2<f32>(-0.28, -0.44), s1 + 0.08, 0.042, 1.15, haze);
    let r2 = laser_ray(p, vec2<f32>(0.0, -0.44),   s3,        0.048, 1.25 + beat_env * 0.55, haze);
    let r3 = laser_ray(p, vec2<f32>(0.28, -0.44),  s2 - 0.08, 0.042, 1.15, haze);
    let r4 = laser_ray(p, vec2<f32>(0.56, -0.44),  s2 + 0.22, 0.055, 1.05 + mid * 0.3, haze);

    // Side cross-truss accent razor beams
    let r5 = laser_ray(p, vec2<f32>(-0.78, -0.26), 0.42 + 0.16 * sin(t * 1.3), 0.025, 0.95 + high * 0.4, haze);
    let r6 = laser_ray(p, vec2<f32>(0.78, -0.26),  PI - 0.42 - 0.16 * sin(t * 1.3), 0.025, 0.95 + high * 0.4, haze);

    let cyan_sum = r0.y + r2.y + r4.y;
    let cobalt_sum = r1.y + r3.y;
    let amber_sum = r5.y + r6.y;
    let core_sum = r0.x + r1.x + r2.x + r3.x + r4.x + r5.x + r6.x;

    col += COL_CYAN * cyan_sum * 0.72;
    col += COL_COBALT * cobalt_sum * 0.85;
    col += COL_AMBER * amber_sum * 0.65;
    col += COL_WHITE * core_sum * 0.95;

    // Truss Emitter Lens Flare Nodes (analytic 5-node periodic spacing across [-0.56, 0.56])
    if (abs(p.x) < 0.72 && abs(p.y + 0.44) < 0.22) {
        let cell_x = p.x - clamp(round(p.x / 0.28), -2.0, 2.0) * 0.28;
        let ep = vec2<f32>(cell_x, p.y + 0.44);
        let d_e = length(ep);
        let star = exp(-abs(ep.y) * 260.0) * exp(-abs(ep.x) * 35.0) * 0.9;
        let flare = exp(-d_e * 55.0) * 1.15 + star;
        col += mix(COL_CYAN, COL_WHITE, 0.6) * flare * (0.65 + 0.35 * beat_env);
    }

    // Subtle stage floor specular reflection line
    let floor_line = exp(-abs(p.y - 0.38) * 38.0) * (0.25 + 0.45 * haze);
    col += mix(COL_COBALT, COL_AMBER, 0.5 + 0.5 * sin(p.x * 4.0 + t)) * floor_line;

    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 2: GlitchWave — Cybernetic Chromatic Data-Ribbon & Scan Displacement ----------

fn data_wave_trace(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32) -> vec2<f32> {
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 3.0);
    let band = floor(uv.y * 42.0);
    let rnd = hash21(vec2<f32>(band, floor(t * 10.0)));
    let disp = select(0.0, (rnd - 0.5) * 0.075 * (0.4 + beat_env), rnd > 0.88);
    let x = uv.x + disp;
    let y = uv.y - 0.5;

    // Carrier wave + harmonics
    let w_main = 0.14 * sin(x * 11.0 + t * 3.1 + sin(x * 4.0 - t * 1.8) * 1.3) * (0.65 + low * 0.65);
    let w_sub1 = 0.09 * sin(x * 23.0 - t * 4.6 + cos(x * 9.0 + t * 2.2) * 0.9) * (0.55 + mid * 0.6);
    let w_sub2 = 0.05 * cos(x * 37.0 + t * 5.8);

    let d1 = abs(y - w_main);
    let d2 = abs(y - (w_main * 0.5 + w_sub1));
    let d3 = abs(y + w_sub1 * 0.7 - w_sub2);

    let sharp = exp(-d1 * 135.0) * 1.45 + exp(-d2 * 165.0) * 0.95 + exp(-d3 * 190.0) * 0.70;
    let glow = exp(-d1 * 28.0) * 0.25 + exp(-d2 * 36.0) * 0.15;
    return vec2<f32>(sharp, glow);
}

fn shader_glitch_wave(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);
    let disp = 0.0035 + 0.0075 * high + 0.004 * beat_env;

    let r_t = data_wave_trace(uv + vec2<f32>(disp, 0.0), t, beat, low, mid);
    let g_t = data_wave_trace(uv, t, beat, low, mid);
    let b_t = data_wave_trace(uv - vec2<f32>(disp, 0.0), t, beat, low, mid);

    var col = COL_VOID;
    // Crisp cyan/violet/amber chromatic data ribbon separation
    col += COL_AMBER * r_t.x * 0.55;
    col += COL_CYAN * g_t.x * 0.95;
    col += COL_VIOLET * b_t.x * 0.70;
    col += COL_WHITE * pow(max(g_t.x, 0.0), 1.6) * 0.75;
    col += COL_COBALT * (r_t.y + g_t.y + b_t.y) * 0.35;

    // Fine precision oscilloscope center reticle + scale ticks
    let px = px_scale();
    let baseline = 1.0 - smoothstep(0.0, px * 1.1, abs(uv.y - 0.5));
    let ticks = (1.0 - smoothstep(0.0, px * 1.2, abs(fract(uv.x * 32.0) - 0.5) * 0.03))
        * step(abs(uv.y - 0.5), 0.015);
    col += COL_ICE_BLUE * (baseline * 0.20 + ticks * 0.35);

    // Subtle crisp OLED micro-scanline modulation
    let scan = 0.90 + 0.10 * sin(uv.y * u.resolution.y * PI);
    return max(col * scan, vec3<f32>(0.0));
}

// ---------- Shader 3: PulseScan — Precision Lidar / Tactical Concentric Telemetry HUD ----------

fn shader_pulse_scan(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let r = length(p);
    let angle = atan2(p.y, select(p.x, 1e-6, abs(p.x) < 1e-6 && abs(p.y) < 1e-6));
    let px = px_scale();
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);

    var col = COL_VOID;

    // 5 Precision concentric range rings
    let ring_radii = array<f32, 5>(0.09, 0.18, 0.27, 0.36, 0.45);
    for (var i: u32 = 0u; i < 5u; i = i + 1u) {
        let line_w = select(px * 1.1, px * 1.6, i == 2u || i == 4u);
        let ring = 1.0 - smoothstep(0.0, line_w, abs(r - ring_radii[i]));
        col += COL_ICE_BLUE * ring * select(0.28, 0.52, i == 2u || i == 4u);
    }

    // Rotating segmented tactical arcs
    let arc1_mask = step(0.15, sin((angle + t * 0.65) * 3.0));
    let arc2_mask = step(0.25, cos((angle - t * 0.45) * 4.0));
    let arc1 = (1.0 - smoothstep(0.0, px * 2.2, abs(r - 0.225))) * arc1_mask;
    let arc2 = (1.0 - smoothstep(0.0, px * 1.8, abs(r - 0.315))) * arc2_mask;
    col += COL_CYAN * arc1 * (0.75 + mid * 0.4) + COL_COBALT * arc2 * 0.65;

    // 60-tick azimuth compass bezel at r = 0.40..0.42
    let tick_phase = fract(((angle + PI) / TAU) * 60.0) - 0.5;
    let major_phase = fract(((angle + PI) / TAU) * 12.0) - 0.5;
    let is_tick = 1.0 - smoothstep(0.05, 0.14, abs(tick_phase));
    let is_major = 1.0 - smoothstep(0.02, 0.06, abs(major_phase));
    let tick_band = smoothstep(0.395, 0.40, r) * (1.0 - smoothstep(0.415 + 0.015 * is_major, 0.42 + 0.015 * is_major, r));
    col += COL_ICE_BLUE * is_tick * tick_band * (0.35 + 0.45 * is_major);

    // Orthogonal precision hairlines
    let ch_mask = smoothstep(0.04, 0.06, r) * (1.0 - smoothstep(0.45, 0.47, r));
    let ch_x = (1.0 - smoothstep(0.0, px * 1.0, abs(p.x))) * ch_mask;
    let ch_y = (1.0 - smoothstep(0.0, px * 1.0, abs(p.y))) * ch_mask;
    col += COL_ICE_BLUE * (ch_x + ch_y) * 0.25;

    // Rotating Lidar Sweep Vector + Clean Exponential Decay Trail
    let sweep = fract(t * 0.42) * TAU - PI;
    let delta = fract((sweep - angle) / TAU);
    let inside = 1.0 - smoothstep(0.445, 0.455, r);
    let trail = pow(max(1.0 - delta, 0.0), 7.0) * inside;
    let leading = exp(-delta * 140.0) * inside;
    col += COL_COBALT * trail * (0.65 + mid * 0.45);
    col += COL_WHITE * leading * 1.25;

    // Beat-synced crisp expanding shockwave ring
    let shock_r = fract(beat) * 0.46;
    let shock_fade = pow(max(1.0 - fract(beat), 0.0), 1.4);
    let shock = (1.0 - smoothstep(0.0, px * 2.4, abs(r - shock_r))) * shock_fade;
    col += COL_AMBER * shock * (1.2 + low * 0.6);

    // Tactical crosshair target lock blips
    let targets = array<vec2<f32>, 3>(
        vec2<f32>(0.21, -0.13),
        vec2<f32>(-0.26, 0.16),
        vec2<f32>(0.08, 0.28)
    );
    for (var i: u32 = 0u; i < 3u; i = i + 1u) {
        let tp = p - targets[i];
        let td = length(tp);
        let t_ang = atan2(tp.y + targets[i].y, tp.x + targets[i].x);
        let t_delta = fract((sweep - t_ang) / TAU);
        let t_lit = 0.25 + 0.95 * pow(max(1.0 - t_delta, 0.0), 4.0);
        let dot_c = exp(-td * 110.0) * 1.2;
        let ring_t = (1.0 - smoothstep(0.0, px * 1.2, abs(td - 0.024))) * 0.85;
        col += COL_AMBER * (dot_c + ring_t) * t_lit * (0.8 + high * 0.4);
    }

    // Center telemetry hub
    col += COL_WHITE * exp(-r * 95.0) * (0.9 + beat_env * 0.5);
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 4: TestBars — Broadcast EBU/SMPTE HD Color Bars + Safe-Action Reticle ----------

fn shader_test_bars(uv: vec2<f32>, t: f32) -> vec3<f32> {
    var col = vec3<f32>(0.0);
    let px = px_scale();

    let bar_idx = clamp(i32(floor(uv.x * 7.0)), 0, 6);
    var top_bar = vec3<f32>(0.78);
    if (bar_idx == 1) { top_bar = vec3<f32>(0.78, 0.78, 0.0); }
    else if (bar_idx == 2) { top_bar = vec3<f32>(0.0, 0.78, 0.78); }
    else if (bar_idx == 3) { top_bar = vec3<f32>(0.0, 0.78, 0.0); }
    else if (bar_idx == 4) { top_bar = vec3<f32>(0.78, 0.0, 0.78); }
    else if (bar_idx == 5) { top_bar = vec3<f32>(0.78, 0.0, 0.0); }
    else if (bar_idx == 6) { top_bar = vec3<f32>(0.0, 0.0, 0.78); }

    var mid_bar = vec3<f32>(0.06);
    if (bar_idx == 0) { mid_bar = vec3<f32>(0.0, 0.0, 0.78); }
    else if (bar_idx == 2) { mid_bar = vec3<f32>(0.78, 0.0, 0.78); }
    else if (bar_idx == 4) { mid_bar = vec3<f32>(0.0, 0.78, 0.78); }
    else if (bar_idx == 6) { mid_bar = vec3<f32>(0.78); }

    if (uv.y < 0.67) {
        col = top_bar;
    } else if (uv.y < 0.75) {
        col = mid_bar;
    } else {
        if (uv.x < 0.20) {
            col = vec3<f32>(0.03, 0.14, 0.30); // -I
        } else if (uv.x < 0.42) {
            col = vec3<f32>(1.25); // 100% Reference White (stays crisp post-ACES)
        } else if (uv.x < 0.76) {
            let ramp = (uv.x - 0.42) / 0.34;
            col = vec3<f32>(ramp * 1.1);
        } else {
            // PLUGE superblack / black / +4% reference steps
            let sub = (uv.x - 0.76) / 0.24;
            if (sub < 0.33) { col = vec3<f32>(0.01); }
            else if (sub < 0.66) { col = vec3<f32>(0.045); }
            else { col = vec3<f32>(0.11); }
        }
    }

    let p = to_centered_aspect(uv);
    let r = length(p);
    let circle_outer = 1.0 - smoothstep(0.0, px * 1.8, abs(r - 0.32));
    let circle_inner = 1.0 - smoothstep(0.0, px * 1.3, abs(r - 0.16));
    let cross_h = (1.0 - smoothstep(0.0, px * 1.2, abs(p.y))) * step(abs(p.x), 0.42);
    let cross_v = (1.0 - smoothstep(0.0, px * 1.2, abs(p.x))) * step(abs(p.y), 0.42);
    let diag1 = (1.0 - smoothstep(0.0, px * 1.2, abs(p.x - p.y) * 0.7071)) * step(r, 0.32);
    let diag2 = (1.0 - smoothstep(0.0, px * 1.2, abs(p.x + p.y) * 0.7071)) * step(r, 0.32);

    // Safe-Action (90%) & Safe-Title (80%) broadcast frame brackets
    let safe_90 = max(abs(uv.x - 0.5) - 0.45, abs(uv.y - 0.5) - 0.45);
    let safe_80 = max(abs(uv.x - 0.5) - 0.40, abs(uv.y - 0.5) - 0.40);
    let box_90 = 1.0 - smoothstep(0.0, px * 1.2, abs(safe_90));
    let box_80 = 1.0 - smoothstep(0.0, px * 1.0, abs(safe_80));

    let overlay = clamp(
        circle_outer + circle_inner * 0.7 + cross_h + cross_v + (diag1 + diag2) * 0.5 + box_90 * 0.6 + box_80 * 0.4,
        0.0,
        1.0
    );
    col = mix(col, COL_WHITE * 1.2, overlay * 0.88);

    // Live sync hub beacon
    let pulse = 0.5 + 0.5 * sin(t * 5.0);
    let dot_mask = 1.0 - smoothstep(0.012, 0.020, r);
    col = mix(col, mix(COL_AMBER * 1.3, COL_WHITE * 1.3, pulse), dot_mask);
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 5: StageGrid — Architectural Brutalist Perspective Wireframe Stage ----------
// ZERO cheesy vaporwave sun: crisp architectural stage grid + vertical light pillars + obsidian fog.

fn shader_stage_grid(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let horizon = 0.42;
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.4);
    let px = px_scale();

    if (uv.y <= horizon) {
        // Deep architectural obsidian sky + subtle vertical stage wing light pillars
        let sky_dist = max(horizon - uv.y, 0.0);
        var sky = COL_VOID;
        let pillar_x = abs(fract(p.x * 2.5 + 0.5) - 0.5);
        let pillar_col = exp(-pillar_x * 28.0) * exp(-sky_dist * 4.5) * (0.25 + 0.35 * mid);
        let pillar_edge = (1.0 - smoothstep(0.0, px * 4.0, pillar_x * 0.4)) * exp(-sky_dist * 6.0) * 0.25;
        sky += COL_COBALT * pillar_col + COL_ICE_BLUE * pillar_edge;
        // Crisp razor horizon architectural datum line
        let h_line = exp(-sky_dist * 140.0) * (0.75 + low * 0.45);
        sky += mix(COL_CYAN, COL_WHITE, 0.45) * h_line;
        return max(sky, vec3<f32>(0.0));
    }

    // 3D Perspective architectural stage floor
    let depth = max(uv.y - horizon, 0.005);
    let gx = (p.x / depth) * 0.55;
    let gz = (0.36 / depth) + t * 1.45;

    // Major 1m structural grid + minor 0.25m sub-grid
    let fx_maj = abs(fract(gx) - 0.5);
    let fz_maj = abs(fract(gz) - 0.5);
    let fx_min = abs(fract(gx * 4.0) - 0.5);
    let fz_min = abs(fract(gz * 4.0) - 0.5);

    let aa = 0.018 + 0.022 * (1.0 - smoothstep(0.0, 0.25, depth));
    let maj_x = 1.0 - smoothstep(0.012, 0.012 + aa, fx_maj);
    let maj_z = 1.0 - smoothstep(0.014, 0.014 + aa, fz_maj);
    let maj_grid = max(maj_x, maj_z);

    let min_x = 1.0 - smoothstep(0.015, 0.045, fx_min);
    let min_z = 1.0 - smoothstep(0.015, 0.045, fz_min);
    let min_grid = max(min_x, min_z);

    let fog = smoothstep(0.005, 0.22, depth);
    var col = COL_VOID;

    col += COL_SLATE * min_grid * fog * 0.65;
    let wire_col = mix(COL_ICE_BLUE, COL_CYAN, clamp(0.35 + mid * 0.45, 0.0, 1.0));
    col += wire_col * maj_grid * fog * (0.85 + 0.35 * beat_env);

    // Beat-driven Z-traveling light pulse along the structural floor
    let wave_z = exp(-abs(fract(gz * 0.16 - beat * 0.5) - 0.5) * 18.0);
    col += COL_AMBER * maj_grid * wave_z * fog * (0.75 + low * 0.5);

    // Crisp intersection vertex nodes
    let node_d = length(vec2<f32>(fx_maj, fz_maj));
    col += COL_WHITE * exp(-node_d * 22.0) * fog * (0.35 + high * 0.55 + beat_env * 0.4);

    // Horizon datum glow
    col += COL_CYAN * exp(-depth * 110.0) * 0.65;
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 6: ObsidianMonolith — 3D SDF Raymarched Floating Brutalist Monoliths ----------

fn map_monolith(q_in: vec3<f32>, t: f32, beat_env: f32, low: f32) -> vec2<f32> {
    // Returns (signed_distance, fissure_glow_mask)
    var q = q_in;
    q.y -= sin(t * 0.85) * 0.06;
    let xz = rot2(q.xz, t * 0.28);
    q = vec3<f32>(xz.x, q.y, xz.y);
    let xy = rot2(q.xy, 0.12 * sin(t * 0.5));
    q = vec3<f32>(xy.x, xy.y, q.z);

    // Main chamfered brutalist obsidian monolith with carved geometric portal slot
    let d_body = sd_box3(q, vec3<f32>(0.36, 0.72, 0.18)) - 0.025;
    let d_slot = sd_box3(q - vec3<f32>(0.0, 0.08, 0.0), vec3<f32>(0.13, 0.36, 0.30));
    let d_main = max(d_body, -d_slot);

    // Symmetric pair of orbiting satellite obsidian shards
    let sat_orb = rot2(q_in.xz, -t * 0.6);
    let s1 = vec3<f32>(abs(sat_orb.x) - 0.68, q_in.y - 0.16 * sin(t * 1.1), sat_orb.y);
    let d_sat = sd_box3(s1, vec3<f32>(0.085, 0.22, 0.07)) - 0.012;

    let d_total = min(d_main, d_sat);

    // Emissive laser fissure channels carved across monolith faces
    let seam_a = abs(abs(q.y) - (0.28 + 0.05 * low));
    let seam_b = abs(q.x + q.y * 0.45);
    let fissure = (1.0 - smoothstep(0.008, 0.024, seam_a))
        + (1.0 - smoothstep(0.006, 0.020, seam_b)) * step(abs(d_main), 0.04);
    let glow_mask = clamp(fissure * (0.7 + 0.55 * beat_env), 0.0, 1.5);
    return vec2<f32>(d_total, glow_mask);
}

fn calc_monolith_normal(p: vec3<f32>, t: f32, beat_env: f32, low: f32) -> vec3<f32> {
    let e = 0.0025;
    let d0 = map_monolith(p + vec3<f32>(e, -e, -e), t, beat_env, low).x;
    let d1 = map_monolith(p + vec3<f32>(-e, -e, e), t, beat_env, low).x;
    let d2 = map_monolith(p + vec3<f32>(-e, e, -e), t, beat_env, low).x;
    let d3 = map_monolith(p + vec3<f32>(e, e, e), t, beat_env, low).x;
    return normalize(
        vec3<f32>(1.0, -1.0, -1.0) * d0
        + vec3<f32>(-1.0, -1.0, 1.0) * d1
        + vec3<f32>(-1.0, 1.0, -1.0) * d2
        + vec3<f32>(1.0, 1.0, 1.0) * d3
    );
}

fn shader_obsidian_monolith(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.4);

    let ro = vec3<f32>(0.0, 0.14, -2.95);
    let rd = normalize(vec3<f32>(p.x, -p.y - 0.04, 1.65));

    // Bounding sphere around floating monolith cluster (radius ~1.45 around origin)
    var col = COL_VOID;
    // Subtle deep studio backdrop rim halo behind monolith
    let bg_r = length(p);
    col += COL_COBALT * exp(-bg_r * 3.8) * (0.14 + 0.08 * mid);

    // Analytic reflective stage floor at y = -0.92
    var t_floor = 100.0;
    if (rd.y < -0.001) {
        let tf = (-0.92 - ro.y) / rd.y;
        if (tf > 0.0 && tf < 18.0) {
            t_floor = tf;
        }
    }

    // Raymarch monoliths with analytic bounding-sphere culling (<= 24 steps)
    let b_sph = dot(ro, rd);
    let c_sph = dot(ro, ro) - 1.08 * 1.08;
    let h_sph = b_sph * b_sph - c_sph;

    var t_ray = 0.0;
    var hit = false;
    var min_d = sqrt(max(c_sph - b_sph * b_sph, 0.0));
    var hit_glow = 0.0;

    if (h_sph > 0.0) {
        let sq = sqrt(h_sph);
        t_ray = max(0.5, -b_sph - sq);
        let t_end = min(t_floor, -b_sph + sq);
        min_d = 10.0;
        for (var i: u32 = 0u; i < 24u; i = i + 1u) {
            if (t_ray > t_end) {
                break;
            }
            let pos = ro + rd * t_ray;
            let res = map_monolith(pos, t, beat_env, low);
            min_d = min(min_d, res.x);
            if (res.x < 0.003) {
                hit = true;
                hit_glow = res.y;
                break;
            }
            t_ray += res.x * 0.95;
        }
    }

    if (hit) {
        let hp = ro + rd * t_ray;
        let n = calc_monolith_normal(hp, t, beat_env, low);
        let v = -rd;
        let fresnel = pow(max(1.0 - max(dot(n, v), 0.0), 0.0), 3.4);

        let key_dir = normalize(vec3<f32>(-0.7, 0.65, -0.45));
        let fill_dir = normalize(vec3<f32>(0.85, 0.25, -0.35));
        let h_key = normalize(key_dir + v);
        let h_fill = normalize(fill_dir + v);

        let diff_k = max(dot(n, key_dir), 0.0);
        let spec_k = pow(max(dot(n, h_key), 0.0), 42.0);
        let spec_f = pow(max(dot(n, h_fill), 0.0), 28.0);

        // Dark brushed obsidian base + crisp dual-tone studio speculars
        var surf = COL_VOID * 1.8 + COL_SLATE * diff_k * 0.55;
        surf += COL_CYAN * (spec_k * 1.45 + fresnel * 1.35 * max(0.0, -n.x + 0.5));
        surf += COL_AMBER * (spec_f * 1.15 + fresnel * 0.95 * max(0.0, n.x + 0.4));
        surf += COL_WHITE * pow(max(dot(n, h_key), 0.0), 128.0) * 1.2;

        // Emissive laser fissures
        let fissure_col = mix(COL_AMBER, COL_CYAN, step(0.0, hp.x * hp.y));
        surf += fissure_col * hit_glow * (1.35 + high * 0.55);
        col = surf;
    } else if (t_floor < 18.0) {
        // Reflective obsidian stage floor with architectural micro-grid & reflected monolith aura
        let fp = ro + rd * t_floor;
        let fgx = abs(fract(fp.x * 1.4) - 0.5);
        let fgz = abs(fract(fp.z * 1.4 - t * 0.3) - 0.5);
        let fgrid = max(1.0 - smoothstep(0.01, 0.035, fgx), 1.0 - smoothstep(0.01, 0.035, fgz));
        let fog = exp(-t_floor * 0.24);
        let refl_aura = exp(-length(fp.xz) * 1.35);
        col += COL_SLATE * fgrid * fog * 0.42;
        col += mix(COL_CYAN, COL_AMBER, 0.4 + 0.4 * sin(t + fp.x)) * refl_aura * fog * (0.45 + beat_env * 0.35);
    }

    // Subtle atmospheric edge bloom around near-misses
    if (!hit) {
        col += COL_CYAN * exp(-min_d * 26.0) * (0.28 + beat_env * 0.22);
    }

    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 7: LiquidChrome — Domain-Warped FBM Liquid Mercury / Iridescent Chrome ----------

fn liquid_height(p: vec2<f32>, t: f32, low: f32) -> f32 {
    let q = vec2<f32>(
        fbm2(p * 2.1 + vec2<f32>(t * 0.16, -t * 0.12)),
        fbm2(p * 2.1 + vec2<f32>(5.2, 1.3) + vec2<f32>(-t * 0.14, t * 0.19))
    );
    let r = vec2<f32>(
        fbm2(p * 2.4 + 1.65 * q + vec2<f32>(1.7, 9.2) + t * 0.20),
        fbm2(p * 2.4 + 1.65 * q + vec2<f32>(8.3, 2.8) - t * 0.17)
    );
    return fbm2(p * 2.5 + (1.45 + low * 0.35) * r);
}

fn shader_liquid_chrome(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.2);
    let eps = 0.008;

    let h0 = liquid_height(p, t, low);
    let hx = liquid_height(p + vec2<f32>(eps, 0.0), t, low);
    let hy = liquid_height(p + vec2<f32>(0.0, eps), t, low);

    let grad = vec2<f32>(h0 - hx, h0 - hy) / eps;
    let n = normalize(vec3<f32>(grad.x * 0.26, -grad.y * 0.26, 1.0));
    let v = normalize(vec3<f32>(-p.x * 0.35, p.y * 0.35, 1.0));
    let r_vec = reflect(-v, n);

    let ndotv = max(dot(n, v), 0.0);
    let fresnel = pow(max(1.0 - ndotv, 0.0), 2.8);

    // Sharp studio softbox reflection bands on dark liquid mercury
    let band1 = smoothstep(0.55, 0.92, sin(r_vec.y * 6.5 + r_vec.x * 2.4 + t * 0.4));
    let band2 = smoothstep(0.68, 0.96, cos(r_vec.x * 7.2 - r_vec.y * 3.1));
    let ridge_spec = pow(clamp(length(grad) * 0.22, 0.0, 1.0), 2.0);

    // Thin-film spectral iridescence
    let irid_phase = ndotv * 1.35 + h0 * 1.4 + t * 0.12;
    let irid = 0.5 + 0.5 * cos(TAU * (irid_phase + vec3<f32>(0.0, 0.33, 0.67)));

    var col = COL_VOID * 1.5;
    col += mix(COL_SLATE, COL_COBALT, 0.45) * band1 * 0.85;
    col += mix(COL_CYAN, COL_WHITE, 0.55) * band2 * (0.95 + high * 0.45);
    col += irid * fresnel * (0.85 + mid * 0.45);
    col += mix(COL_AMBER, COL_WHITE, 0.5) * ridge_spec * (0.45 + beat_env * 0.45);

    let vig = 1.0 - smoothstep(0.5, 1.08, length(p)) * 0.45;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 8: HyperTunnel — 3D Raymarched Infinite Octagonal LED Portal Tunnel ----------

fn sd_octagon(p_in: vec2<f32>) -> f32 {
    let p = abs(p_in);
    let oct = max(p.x, p.y);
    let diag = 0.70710678 * (p.x + p.y);
    return max(oct, diag);
}

fn shader_hyper_tunnel(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);

    let cam_sway = vec2<f32>(0.09 * sin(t * 0.7), 0.07 * cos(t * 0.55));
    let ro = vec3<f32>(cam_sway.x, cam_sway.y, t * 2.6);
    var rd = normalize(vec3<f32>(p.x, -p.y, 1.25));
    let rd_xy = rot2(rd.xy, 0.18 * sin(t * 0.4));
    rd = vec3<f32>(rd_xy.x, rd_xy.y, rd.z);

    var t_ray = 0.2;
    var col = COL_VOID;
    var min_rib_dist = 10.0;

    // 24-step fast tunnel march
    for (var i: u32 = 0u; i < 24u; i = i + 1u) {
        let pos = ro + rd * t_ray;
        let twist = rot2(pos.xy - cam_sway * 0.6, pos.z * 0.14 + 0.3 * sin(t * 0.35));
        let oct_r = sd_octagon(twist);

        // Periodic portal frame ribs along Z
        let z_cell = fract(pos.z * 0.65) - 0.5;
        let rib_indent = 0.10 * exp(-abs(z_cell) * 14.0);
        let tunnel_r = 0.92 - rib_indent - 0.04 * low * sin(pos.z * 1.5);
        let d_wall = tunnel_r - oct_r;

        min_rib_dist = min(min_rib_dist, abs(d_wall) + abs(z_cell) * 0.35);

        if (d_wall < 0.009 || t_ray > 10.5) {
            let z_fog = exp(-t_ray * 0.22);
            let led_strip = exp(-abs(z_cell) * 28.0);
            let chase = exp(-abs(fract(pos.z * 0.18 - beat * 0.5) - 0.5) * 16.0);
            let corner_glow = exp(-abs(abs(twist.x) - abs(twist.y)) * 18.0) * 0.65;

            var wall_col = COL_VOID + COL_SLATE * 0.55;
            wall_col += COL_CYAN * led_strip * (1.25 + mid * 0.55);
            wall_col += COL_COBALT * corner_glow * (0.8 + high * 0.4);
            wall_col += COL_AMBER * chase * (1.1 + beat_env * 0.7);
            wall_col += COL_WHITE * pow(led_strip, 3.0) * 0.85;
            col = wall_col * z_fog;
            break;
        }
        t_ray += max(d_wall * 0.85, 0.055);
    }

    // Center vanishing core aura
    let center_d = length(p);
    col += COL_COBALT * exp(-center_d * 6.5) * (0.35 + beat_env * 0.3);
    col += COL_CYAN * exp(-min_rib_dist * 18.0) * 0.25;
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 9: LaserLattice — Intersecting 3D Volumetric Laser Cage ----------

fn shader_laser_lattice(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.3);
    let rd = normalize(vec3<f32>(p.x, -p.y, 1.45));

    var col = COL_VOID;
    // 6 Depth-layered rotating 3D laser lattice planes intersected analytically
    for (var i: u32 = 0u; i < 6u; i = i + 1u) {
        let fi = f32(i);
        let z_plane = 1.15 + fi * 0.42;
        let hit_xy = (rd.xy / rd.z) * z_plane;

        let spin = t * (0.28 + 0.05 * fi) * select(-1.0, 1.0, (i & 1u) == 0u);
        let gp = rot2(hit_xy, spin) * (2.2 + 0.25 * low);

        // Orthogonal + 45-deg crystalline lattice struts
        let gx = abs(fract(gp.x) - 0.5);
        let gy = abs(fract(gp.y) - 0.5);
        let gd = abs(fract((gp.x + gp.y) * 0.7071) - 0.5);

        let strut_o = min(gx, gy);
        let strut_d = gd;

        let beam_o = exp(-strut_o * (85.0 - 10.0 * fi)) * (0.95 + mid * 0.45);
        let beam_d = exp(-strut_d * 95.0) * (0.65 + high * 0.45);
        let node = exp(-length(vec2<f32>(gx, gy)) * 22.0) * (0.7 + beat_env * 0.6);

        let depth_atten = exp(-fi * 0.26) * smoothstep(2.4, 0.3, length(hit_xy));
        let layer_col = mix(COL_CYAN, COL_VIOLET, fi / 5.0);
        col += layer_col * beam_o * depth_atten * 0.75;
        col += COL_AMBER * beam_d * depth_atten * 0.42;
        col += COL_WHITE * node * depth_atten * 0.85;
    }

    // Subtle deep stage haze vignette
    let vig = 1.0 - smoothstep(0.45, 1.05, length(p)) * 0.55;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 10: CausticGlass — Subsurface Refracted Glass Prism Caustics ----------

fn caustic_pattern(p_in: vec2<f32>, t: f32, low: f32) -> f32 {
    var p = p_in * 3.4 + vec2<f32>(0.7, -0.5);
    var acc = 0.0;
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let fi = f32(i);
        let ti = t * (0.65 - 0.12 * fi);
        p += vec2<f32>(
            cos(ti - p.y * 1.35) + sin(ti * 0.8 + p.x * 1.15),
            sin(ti - p.x * 1.35) + cos(ti * 0.8 - p.y * 1.15)
        ) * (0.58 + 0.08 * low);
        let s = sin(p.x + ti * 0.5) + cos(p.y - ti * 0.45);
        let ridge = 1.0 / (1.0 + (s * s) * 28.0);
        acc += ridge * ridge;
    }
    return clamp(acc * 0.62, 0.0, 2.2);
}

fn shader_caustic_glass(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let r = length(p);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.2);
    let disp_dir = normalize(p + vec2<f32>(0.002, -0.001));
    let disp = (0.018 + 0.016 * high + 0.010 * beat_env) * (0.45 + r);

    // Real chromatic spectral dispersion across R / G / B channels
    let c_r = caustic_pattern(p + disp_dir * disp, t, low);
    let c_g = caustic_pattern(p, t + 0.03, low);
    let c_b = caustic_pattern(p - disp_dir * disp, t + 0.06, low);

    // Deep refracted glass substrate + luminous caustic filaments + spectral prism edges
    var col = COL_VOID + COL_SLATE * 0.45 * (1.0 - smoothstep(0.0, 0.95, r));
    col += COL_COBALT * (0.14 + c_g * 0.22) * (1.0 - smoothstep(0.1, 1.05, r));
    col += COL_AMBER * c_r * (0.85 + beat_env * 0.25);
    col += COL_CYAN * c_g * (1.10 + mid * 0.35);
    col += COL_COBALT * c_b * 1.15;
    col += COL_VIOLET * max(c_b - c_r, 0.0) * 0.85;
    col += COL_WHITE * pow(max(c_g, 0.0), 1.65) * 0.78;

    let vig = 1.0 - smoothstep(0.62, 1.18, r) * 0.42;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 11: KineticRibbon — Sculptural 3D Twisted Metallic Ribbon ----------

fn map_ribbon(q_in: vec3<f32>, t: f32, low: f32, mid: f32) -> f32 {
    let xz = rot2(q_in.xz, t * 0.42);
    let q = vec3<f32>(xz.x, q_in.y, xz.y);

    let ang = atan2(q.z, select(q.x, 1e-6, abs(q.x) < 1e-6 && abs(q.z) < 1e-6));
    let major_r = 0.64 + 0.07 * sin(ang * 2.0 + t * 1.1) * (0.7 + low * 0.5);
    let wave_y = 0.19 * sin(ang * 3.0 - t * 1.35) * (0.75 + mid * 0.45);

    let local_p = vec2<f32>(length(q.xz) - major_r, q.y - wave_y);
    let twisted = rot2(local_p, ang * 2.5 + t * 0.95);

    // Sleek flattened sculptural metallic ribbon cross-section
    let d_rect = abs(twisted) - vec2<f32>(0.135, 0.022);
    return (length(max(d_rect, vec2<f32>(0.0))) + min(max(d_rect.x, d_rect.y), 0.0) - 0.008) * 0.68;
}

fn calc_ribbon_normal(p: vec3<f32>, t: f32, low: f32, mid: f32) -> vec3<f32> {
    let e = 0.003;
    let d0 = map_ribbon(p + vec3<f32>(e, -e, -e), t, low, mid);
    let d1 = map_ribbon(p + vec3<f32>(-e, -e, e), t, low, mid);
    let d2 = map_ribbon(p + vec3<f32>(-e, e, -e), t, low, mid);
    let d3 = map_ribbon(p + vec3<f32>(e, e, e), t, low, mid);
    return normalize(
        vec3<f32>(1.0, -1.0, -1.0) * d0
        + vec3<f32>(-1.0, -1.0, 1.0) * d1
        + vec3<f32>(-1.0, 1.0, -1.0) * d2
        + vec3<f32>(1.0, 1.0, 1.0) * d3
    );
}

fn shader_kinetic_ribbon(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.3);

    let ro = vec3<f32>(0.0, 0.24, -2.35);
    let rd = normalize(vec3<f32>(p.x, -p.y - 0.09, 1.65));

    // Bounding sphere culling around kinetic ribbon (radius ~1.05)
    let b_sph = dot(ro, rd);
    let c_sph = dot(ro, ro) - 1.05 * 1.05;
    let h_sph = b_sph * b_sph - c_sph;

    var t_ray = 0.0;
    var hit = false;
    var min_d = sqrt(max(c_sph - b_sph * b_sph, 0.0));
    if (h_sph > 0.0) {
        let sq = sqrt(h_sph);
        t_ray = max(0.8, -b_sph - sq);
        let t_end = min(3.8, -b_sph + sq);
        min_d = 10.0;
        for (var i: u32 = 0u; i < 24u; i = i + 1u) {
            if (t_ray > t_end) {
                break;
            }
            let pos = ro + rd * t_ray;
            let d = map_ribbon(pos, t, low, mid);
            min_d = min(min_d, d);
            if (d < 0.003) {
                hit = true;
                break;
            }
            t_ray += d;
        }
    }

    var col = COL_VOID;
    if (hit) {
        let hp = ro + rd * t_ray;
        let n = calc_ribbon_normal(hp, t, low, mid);
        let v = -rd;
        let fresnel = pow(max(1.0 - max(dot(n, v), 0.0), 0.0), 2.8);

        let key = normalize(vec3<f32>(-0.65, 0.75, -0.4));
        let rim = normalize(vec3<f32>(0.75, -0.35, 0.5));
        let h_key = normalize(key + v);

        let diff = max(dot(n, key), 0.0);
        let spec = pow(max(dot(n, h_key), 0.0), 56.0);
        let rim_l = pow(max(dot(n, rim), 0.0), 3.0);

        col = COL_SLATE * (0.35 + diff * 0.85);
        col += COL_CYAN * (fresnel * 1.25 + spec * 0.85);
        col += COL_AMBER * rim_l * (0.85 + beat_env * 0.55);
        col += COL_WHITE * pow(max(dot(n, h_key), 0.0), 140.0) * (1.1 + high * 0.5);
    } else {
        col += COL_COBALT * exp(-min_d * 20.0) * (0.28 + beat_env * 0.25);
    }

    let vig = 1.0 - smoothstep(0.5, 1.08, length(p)) * 0.45;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader Dispatch, Compositing & Post-FX ----------

fn eval_shader(shader_id: u32, uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> vec3<f32> {
    switch shader_id {
        case 0u:  { return shader_audio_fft(uv, t, beat, low, mid, high); }
        case 1u:  { return shader_prism_beams(uv, t, beat, low, mid, high); }
        case 2u:  { return shader_glitch_wave(uv, t, beat, low, mid, high); }
        case 3u:  { return shader_pulse_scan(uv, t, beat, low, mid, high); }
        case 4u:  { return shader_test_bars(uv, t); }
        case 5u:  { return shader_stage_grid(uv, t, beat, low, mid, high); }
        case 6u:  { return shader_obsidian_monolith(uv, t, beat, low, mid, high); }
        case 7u:  { return shader_liquid_chrome(uv, t, beat, low, mid, high); }
        case 8u:  { return shader_hyper_tunnel(uv, t, beat, low, mid, high); }
        case 9u:  { return shader_laser_lattice(uv, t, beat, low, mid, high); }
        case 10u: { return shader_caustic_glass(uv, t, beat, low, mid, high); }
        case 11u: { return shader_kinetic_ribbon(uv, t, beat, low, mid, high); }
        default:  { return shader_audio_fft(uv, t, beat, low, mid, high); }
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
            // Add (HDR unclamped — ACES tonemap at end prevents blown-out muddy blobs!)
            return max(dst + src * a, vec3<f32>(0.0));
        }
        case 2u: {
            // Screen (HDR-safe)
            let d_c = clamp(dst, vec3<f32>(0.0), vec3<f32>(1.0));
            let s_c = clamp(src, vec3<f32>(0.0), vec3<f32>(1.0));
            let screened = vec3<f32>(1.0) - (vec3<f32>(1.0) - d_c) * (vec3<f32>(1.0) - s_c);
            return mix(dst, max(dst, screened), a);
        }
        case 3u: {
            // Multiply
            return mix(dst, dst * clamp(src, vec3<f32>(0.0), vec3<f32>(1.5)), a);
        }
        case 4u: {
            // Add50 (HDR unclamped)
            return max(dst + src * (0.5 * a), vec3<f32>(0.0));
        }
        case 5u: {
            // LumaKey
            let luma = dot(src, vec3<f32>(0.2126, 0.7152, 0.0722));
            let key = smoothstep(0.08, 0.30, luma);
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

fn apply_spatial_fx_uv(uv_in: vec2<f32>) -> vec2<f32> {
    if (u.flags.y != 0u) {
        return uv_in;
    }
    var uv = uv_in;

    // Bilateral horizontal mirror around stage center X
    if (u.fx_c.y > 0.5) {
        uv.x = 0.5 - abs(uv.x - 0.5);
    }

    // Radial N-fold mirror kaleidoscope
    let segs = u.fx_c.x;
    if (segs >= 2.0) {
        let aspect = aspect_vec();
        var p = vec2<f32>((uv.x - 0.5) * aspect, uv.y - 0.5);
        let r = length(p);
        let a = atan2(p.y, select(p.x, 1e-6, abs(p.x) < 1e-6 && abs(p.y) < 1e-6));
        let sector_angle = TAU / segs;
        let folded = abs(fract((a + PI) / sector_angle) * 2.0 - 1.0) * (sector_angle * 0.5);
        p = vec2<f32>(cos(folded), sin(folded)) * r;
        uv = vec2<f32>(p.x / aspect + 0.5, p.y + 0.5);
    }

    return uv;
}

fn eval_composite(uv_raw: vec2<f32>) -> vec3<f32> {
    let uv = apply_spatial_fx_uv(uv_raw);
    let t = u.time_fft.x;
    let beat = u.time_fft.y;
    let low = u.time_fft.z;
    let mid = u.time_fft.w;
    let high = u.mix_ctrl.x;
    let crossfader = clamp(u.mix_ctrl.z, 0.0, 1.0);

    var canvas = vec3<f32>(0.0, 0.0, 0.0);

    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let layer = u.layers[i];
        if (layer.flags_u.x == 0u || layer.xform_b.z > 0.5) {
            continue;
        }
        let luv = transform_layer_uv(uv, layer);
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

        // Specular HDR Stage Bloom (soft-knee luminance lift before ACES rolloff)
        if (u.fx_c.z > 0.001) {
            let bloom = clamp(u.fx_c.z, 0.0, 2.5);
            let luma = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
            let knee = smoothstep(0.18, 1.15, luma);
            col += col * knee * bloom * 1.15;
            col += mix(COL_COBALT, COL_CYAN, 0.5) * pow(max(luma, 0.0), 1.4) * bloom * 0.14;
        }

        // Chroma Grade (saturation)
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
                col = mix(col, vec3<f32>(1.6), flash * 0.85);
            }
        }
    }

    // ACES Filmic Tone Mapping prevents multi-layer Add/Screen blowout while keeping obsidian blacks crisp
    col = aces_tonemap(col) * clamp(u.mix_ctrl.y, 0.0, 1.0);
    return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
