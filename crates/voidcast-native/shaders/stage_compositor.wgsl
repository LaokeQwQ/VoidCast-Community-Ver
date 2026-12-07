// VoidCast Studio — Unified Procedural Generator & Multi-Layer Stage Compositor (WGSL)
// Targets Bgra8Unorm directly (wgpu writes BGRA byte order into the texture for zero-swap GPUI RenderImage).
// 12 Cinema / Architectural Concert-Grade Shaders + Per-Layer Variant Seed + HDR Multi-Layer Blend + Post-FX + ACES.

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

// Cinema / Architectural Stage Palette (linear-friendly HDR space)
const COL_VOID: vec3<f32>     = vec3<f32>(0.004, 0.005, 0.009); // True deep obsidian (~#040508)
const COL_SLATE: vec3<f32>    = vec3<f32>(0.016, 0.020, 0.030); // Architectural brushed slate
const COL_COBALT: vec3<f32>   = vec3<f32>(0.085, 0.280, 0.620); // Restrained deep architectural cobalt
const COL_STEEL: vec3<f32>    = vec3<f32>(0.290, 0.455, 0.650); // Studio steel-blue
const COL_ICE_BLUE: vec3<f32> = vec3<f32>(0.480, 0.675, 0.860); // Muted studio ice-blue (#6a9bcc / #7ab0dc)
const COL_AMBER: vec3<f32>    = vec3<f32>(0.910, 0.430, 0.130); // Warm architectural tungsten amber
const COL_TERRA: vec3<f32>    = vec3<f32>(0.800, 0.410, 0.270); // Refined terracotta rim (#d97757)
const COL_PLATINUM: vec3<f32> = vec3<f32>(0.800, 0.835, 0.890); // Satin platinum / silver
const COL_WHITE: vec3<f32>    = vec3<f32>(0.955, 0.965, 0.980); // Crisp studio white

struct LayerUniform {
    // x = active (0/1), y = shader (0..11), z = blend (0..5), w = bus (0..2)
    flags_u: vec4<u32>,
    // x = opacity, y = scale, z = offset_x, w = offset_y
    xform_a: vec4<f32>,
    // x = rotation_rad, y = playhead, z = bypassed (0/1), w = variant_seed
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
    // 4-corner inverse projective homography rows:
    // row0.xyz = row0, row0.w = warp_enabled (0/1)
    warp_row0: vec4<f32>,
    // row1.xyz = row1, row1.w = edge_blend gamma (default 2.2)
    warp_row1: vec4<f32>,
    // row2.xyz = row2, row2.w = reserved
    warp_row2: vec4<f32>,
    // x = left, y = right, z = top, w = bottom feather widths in [0..0.5]
    warp_edge: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> u: StageUniforms;

@group(0) @binding(1)
var layer_tex_0: texture_2d<f32>;

@group(0) @binding(2)
var layer_tex_1: texture_2d<f32>;

@group(0) @binding(3)
var layer_tex_2: texture_2d<f32>;

@group(0) @binding(4)
var layer_tex_3: texture_2d<f32>;

@group(0) @binding(5)
var layer_sampler: sampler;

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

// ---------- Core Math, Noise & Seed Helpers ----------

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

// Deterministic per-clip variation vector in [0, 1]^4 (zero at seed == 0.0 preserves canonical framing)
fn seed_params(seed: f32) -> vec4<f32> {
    if (abs(seed) < 1e-5) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    return vec4<f32>(
        fract(sin(seed * 12.9898 + 0.41) * 43758.547),
        fract(sin(seed * 78.233 + 1.73) * 24634.635),
        fract(sin(seed * 39.425 + 2.97) * 19384.271),
        0.5 + 0.5 * sin(seed * 2.399963)
    );
}

fn studio_accent(temp: f32) -> vec3<f32> {
    return mix(COL_ICE_BLUE, COL_TERRA, clamp(temp, 0.0, 1.0));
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

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let v = max(x, vec3<f32>(0.0));
    return clamp((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

// ---------- Shader 0: AudioFft — Minimal Architectural Concentric Rings & High-Density Radial Ticks ----------

fn shader_audio_fft(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let p_raw = to_centered_aspect(uv);
    let cam_shift = vec2<f32>((sv.x - 0.5) * 0.14 * step(1e-4, abs(seed)), (sv.y - 0.5) * 0.06 * step(1e-4, abs(seed)));
    let scale_var = 1.0 + (sv.z - 0.5) * 0.22 * step(1e-4, abs(seed));
    let p = (p_raw - cam_shift) * scale_var;

    let r = length(p);
    let angle = atan2(p.y, select(p.x, 1e-6, abs(p.x) < 1e-6 && abs(p.y) < 1e-6));
    let px = px_scale() * scale_var;

    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.6);
    let bass = clamp(low + beat_env * 0.35, 0.0, 1.5);
    let mids = clamp(mid, 0.0, 1.5);
    let highs = clamp(high, 0.0, 1.5);

    var col = COL_VOID;
    // Ultra-subtle studio datum horizon hairline
    let horizon_line = (1.0 - smoothstep(0.0, px * 1.1, abs(p.y))) * smoothstep(0.46, 0.52, abs(p.x)) * 0.22;
    col += COL_STEEL * horizon_line;

    // Minimal Teenage-Engineering / Ryoji Ikeda center precision reticle
    let core_r = 0.082 + bass * 0.012;
    let core_ring = 1.0 - smoothstep(0.0, px * 1.35, abs(r - core_r));
    let inner_ring = 1.0 - smoothstep(0.0, px * 1.0, abs(r - core_r * 0.52));
    let cross_mask = smoothstep(0.010, 0.014, r) * (1.0 - smoothstep(core_r * 0.76, core_r * 0.84, r));
    let cross_h = (1.0 - smoothstep(0.0, px * 0.9, abs(p.y))) * cross_mask;
    let cross_v = (1.0 - smoothstep(0.0, px * 0.9, abs(p.x))) * cross_mask;
    col += COL_PLATINUM * (core_ring * 0.85 + inner_ring * 0.35 + (cross_h + cross_v) * 0.32);
    col += COL_TERRA * exp(-r * 130.0) * (0.75 + beat_env * 0.55);

    // 108 Razor-thin high-density radial acoustic ticks
    let tick_count = 96.0 + floor(sv.x * 36.0);
    let spin_a = angle + t * (0.14 + 0.08 * sv.y) + sv.z * TAU;
    let norm_a = fract((spin_a + PI) / TAU);
    let sector = floor(norm_a * tick_count);
    let local_a = abs(fract(norm_a * tick_count) - 0.5);
    // Crisp arc-length AA width in polar coordinates
    let ang_w = max(px / max(r, 0.12) * tick_count / TAU, 0.045);
    let tick_mask = 1.0 - smoothstep(ang_w * 0.55, ang_w * 1.45, local_a);

    let harm = 0.42
        + 0.28 * sin(sector * (0.65 + 0.25 * sv.x) + t * 3.4)
        + 0.20 * cos(sector * 1.9 - t * 2.3 + sv.y * 4.0)
        + 0.14 * sin(sector * 4.1 + t * 5.2);
    let tick_len = (0.042 + 0.155 * clamp(harm, 0.05, 1.1)) * (0.62 + mids * 0.48 + highs * 0.28);

    let r_start = core_r + 0.032;
    let r_end = r_start + tick_len;
    let tick_body = smoothstep(r_start - px, r_start + px, r)
        * (1.0 - smoothstep(r_end - px, r_end + px, r))
        * tick_mask;

    let grad = clamp((r - r_start) / max(tick_len, 0.001), 0.0, 1.0);
    let is_major = step(0.92, fract(sector / 8.0 + 0.01));
    let cool_tone = mix(COL_STEEL, COL_ICE_BLUE, grad);
    let warm_tone = mix(cool_tone, COL_PLATINUM, smoothstep(0.65, 1.0, grad));
    col += mix(warm_tone, COL_WHITE, is_major * 0.35) * tick_body * (1.05 + 0.25 * is_major);

    // Razor-thin floating peak-hold micro-ticks
    let peak_r = r_end + 0.018 + 0.010 * beat_env;
    let peak_tick = (1.0 - smoothstep(0.0, px * 1.25, abs(r - peak_r))) * tick_mask;
    let accent = studio_accent(0.72 - sv.w * 0.35);
    col += accent * peak_tick * (0.95 + highs * 0.5);

    // 3 Concentric architectural harmonic rings with segmented gaps
    let arc_a = smoothstep(0.15, 0.35, sin(angle * 3.0 - t * 0.45 + sv.x * TAU));
    let arc_b = smoothstep(-0.1, 0.2, cos(angle * 2.0 + t * 0.32 + sv.y * TAU));
    let ring1 = (1.0 - smoothstep(0.0, px * 1.15, abs(r - 0.335))) * (0.22 + 0.78 * arc_a);
    let ring2 = (1.0 - smoothstep(0.0, px * 1.05, abs(r - 0.388))) * (0.25 + 0.75 * arc_b);
    let ring3 = 1.0 - smoothstep(0.0, px * 1.0, abs(r - 0.435));

    // 12 precision outer degree ticks
    let deg12 = 1.0 - smoothstep(0.02, 0.055, abs(fract(((angle + PI) / TAU) * 12.0) - 0.5));
    let deg_band = smoothstep(0.425, 0.430, r) * (1.0 - smoothstep(0.452, 0.458, r));

    col += COL_STEEL * ring1 * 0.65;
    col += COL_PLATINUM * ring2 * 0.45;
    col += accent * ring3 * (0.30 + beat_env * 0.35);
    col += COL_PLATINUM * deg12 * deg_band * 0.75;

    let vig = 1.0 - smoothstep(0.55, 1.05, r) * 0.50;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 1: PrismBeams — Architectural Concert Truss Volumetric Light Curtains ----------

fn light_curtain_shaft(p: vec2<f32>, apex: vec2<f32>, dir_angle: f32, spread: f32, intensity: f32, haze: f32) -> vec2<f32> {
    let d = p - apex;
    let dir = vec2<f32>(cos(dir_angle), sin(dir_angle));
    let perp = vec2<f32>(-dir.y, dir.x);
    let along = dot(d, dir);
    if (along <= 0.0) {
        return vec2<f32>(0.0, 0.0);
    }
    let across = abs(dot(d, perp));
    let cone_w = 0.0035 + along * spread;
    let core = exp(-across / 0.0024) * exp(-along * 0.48);
    let vol = exp(-across / cone_w) * exp(-along * 0.58) * (0.28 + 0.72 * haze);
    return vec2<f32>(core * intensity, vol * intensity);
}

fn shader_prism_beams(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);
    let px = px_scale();

    // Dark venue atmosphere with slow organic dust haze
    let haze_scale = 3.2 + sv.z * 1.4;
    let haze = fbm2(p * haze_scale + vec2<f32>(t * 0.22 + sv.x * 5.0, -t * 0.14 + sv.y * 3.0));
    var col = COL_VOID + COL_SLATE * haze * 0.20 * smoothstep(-0.48, 0.48, p.y);

    // Subtle dark architectural upper lighting truss beam
    if (p.y < -0.41) {
        let truss_bar = 1.0 - smoothstep(0.0, px * 1.6, abs(p.y + 0.435));
        col += COL_SLATE * (0.35 + 0.55 * truss_bar) * 0.55;
    }

    // Coherent architectural light curtain fan (ZERO clumsy X-crosses!)
    let has_seed = step(1e-4, abs(seed));
    let global_tilt = (sv.x - 0.5) * 0.34 * has_seed;
    let fan_spread = (0.14 + 0.18 * sv.y) * (0.85 + 0.15 * sin(t * 0.45));
    let sway = 0.08 * sin(t * 0.62 + sv.z * TAU);
    let base_ang = 1.5708 + global_tilt + sway;

    let b0 = light_curtain_shaft(p, vec2<f32>(-0.56, -0.44), base_ang - fan_spread * 1.0, 0.042, 0.95 + low * 0.25, haze);
    let b1 = light_curtain_shaft(p, vec2<f32>(-0.28, -0.44), base_ang - fan_spread * 0.5, 0.036, 1.08 + mid * 0.20, haze);
    let b2 = light_curtain_shaft(p, vec2<f32>(0.0, -0.44),   base_ang + 0.03 * cos(t * 0.8), 0.040, 1.18 + beat_env * 0.45, haze);
    let b3 = light_curtain_shaft(p, vec2<f32>(0.28, -0.44),  base_ang + fan_spread * 0.5, 0.036, 1.08 + mid * 0.20, haze);
    let b4 = light_curtain_shaft(p, vec2<f32>(0.56, -0.44),  base_ang + fan_spread * 1.0, 0.042, 0.95 + high * 0.25, haze);

    // Subtle flanking wide atmospheric architectural wash shafts
    let b5 = light_curtain_shaft(p, vec2<f32>(-0.76, -0.44), base_ang - fan_spread * 1.35, 0.085, 0.55 + low * 0.20, haze);
    let b6 = light_curtain_shaft(p, vec2<f32>(0.76, -0.44),  base_ang + fan_spread * 1.35, 0.085, 0.55 + high * 0.20, haze);

    let warm_mix = clamp(0.25 + 0.55 * sv.w * has_seed, 0.0, 0.85);
    let cool_col = mix(COL_ICE_BLUE, COL_STEEL, 0.35);
    let warm_col = mix(COL_TERRA, COL_AMBER, 0.45);

    let cool_vol = b0.y + b2.y + b4.y;
    let warm_vol = b1.y + b3.y + (b5.y + b6.y) * 0.7;
    let core_sum = b0.x + b1.x + b2.x + b3.x + b4.x + (b5.x + b6.x) * 0.4;

    col += mix(cool_col, warm_col, warm_mix * 0.45) * cool_vol * 0.72;
    col += mix(warm_col, cool_col, (1.0 - warm_mix) * 0.35) * warm_vol * 0.58;
    col += COL_WHITE * core_sum * 0.92;

    // Subtle upper truss emitter pinpoints
    if (abs(p.x) < 0.72 && abs(p.y + 0.44) < 0.14) {
        let cell_x = p.x - clamp(round(p.x / 0.28), -2.0, 2.0) * 0.28;
        let ep = vec2<f32>(cell_x, p.y + 0.44);
        let d_e = length(ep);
        let anamorphic = exp(-abs(ep.y) * 300.0) * exp(-abs(ep.x) * 42.0) * 0.75;
        let flare = exp(-d_e * 70.0) * 0.95 + anamorphic;
        col += mix(COL_ICE_BLUE, COL_WHITE, 0.65) * flare * (0.60 + 0.35 * beat_env);
    }

    // Subtle matte stage floor specular bounce
    let floor_line = exp(-abs(p.y - 0.39) * 46.0) * (0.18 + 0.35 * haze);
    col += mix(COL_STEEL, warm_col, 0.35 + 0.35 * sin(p.x * 2.5 + t * 0.6)) * floor_line;

    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 2: GlitchWave — Precision Architectural Data Oscilloscope & Micro-Slice ----------

fn data_wave_trace(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, sv: vec4<f32>, has_seed: f32) -> vec2<f32> {
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 3.0);
    let band = floor(uv.y * (36.0 + 18.0 * sv.x));
    let rnd = hash21(vec2<f32>(band, floor(t * 9.0 + sv.y * 13.0)));
    let disp = select(0.0, (rnd - 0.5) * 0.055 * (0.35 + beat_env), rnd > 0.90);
    let x = uv.x + disp;
    let y = uv.y - 0.5 - (sv.z - 0.5) * 0.12 * has_seed;

    let f1 = 9.5 + sv.x * 5.0 * has_seed;
    let f2 = 21.0 + sv.y * 7.0 * has_seed;
    let w_main = 0.13 * sin(x * f1 + t * 2.7 + sin(x * 3.8 - t * 1.5) * 1.15) * (0.65 + low * 0.55);
    let w_sub1 = 0.075 * sin(x * f2 - t * 4.1 + cos(x * 8.5 + t * 1.9) * 0.85) * (0.50 + mid * 0.55);
    let w_sub2 = 0.035 * cos(x * 35.0 + t * 5.2 + sv.z * 6.0);

    let d1 = abs(y - w_main);
    let d2 = abs(y - (w_main * 0.55 + w_sub1));
    let d3 = abs(y + w_sub1 * 0.65 - w_sub2);

    let sharp = exp(-d1 * 175.0) * 1.35 + exp(-d2 * 210.0) * 0.85 + exp(-d3 * 240.0) * 0.55;
    let glow = exp(-d1 * 32.0) * 0.16 + exp(-d2 * 40.0) * 0.10;
    return vec2<f32>(sharp, glow);
}

fn shader_glitch_wave(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);
    let disp = 0.0022 + 0.0055 * high + 0.003 * beat_env;

    let r_t = data_wave_trace(uv + vec2<f32>(disp, 0.0), t, beat, low, mid, sv, has_seed);
    let g_t = data_wave_trace(uv, t, beat, low, mid, sv, has_seed);
    let b_t = data_wave_trace(uv - vec2<f32>(disp, 0.0), t, beat, low, mid, sv, has_seed);

    var col = COL_VOID;
    // Restrained studio oscilloscope: platinum core + cool ice-blue & subtle terracotta dispersion
    col += COL_TERRA * max(r_t.x - g_t.x * 0.6, 0.0) * 0.85;
    col += COL_ICE_BLUE * g_t.x * 0.72;
    col += COL_STEEL * b_t.x * 0.55;
    col += COL_PLATINUM * pow(max(g_t.x, 0.0), 1.35) * 0.85;
    col += COL_STEEL * (r_t.y + g_t.y + b_t.y) * 0.35;

    // Precision oscilloscope baseline & sub-ticks
    let px = px_scale();
    let base_y = 0.5 + (sv.z - 0.5) * 0.12 * has_seed;
    let baseline = 1.0 - smoothstep(0.0, px * 1.0, abs(uv.y - base_y));
    let ticks = (1.0 - smoothstep(0.0, px * 1.1, abs(fract(uv.x * 32.0) - 0.5) * 0.03))
        * step(abs(uv.y - base_y), 0.014);
    col += COL_STEEL * (baseline * 0.18 + ticks * 0.32);

    let scan = 0.93 + 0.07 * sin(uv.y * u.resolution.y * PI);
    return max(col * scan, vec3<f32>(0.0));
}

// ---------- Shader 3: PulseScan — Precision Lidar / Tactical Concentric Telemetry HUD ----------

fn shader_pulse_scan(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let p = to_centered_aspect(uv);
    let r = length(p);
    let angle = atan2(p.y, select(p.x, 1e-6, abs(p.x) < 1e-6 && abs(p.y) < 1e-6));
    let px = px_scale();
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);

    var col = COL_VOID;
    let accent = studio_accent(0.75 - 0.45 * sv.w * has_seed);

    // 5 Precision concentric range rings
    let ring_radii = array<f32, 5>(0.09, 0.18, 0.27, 0.36, 0.45);
    for (var i: u32 = 0u; i < 5u; i = i + 1u) {
        let line_w = select(px * 1.0, px * 1.45, i == 2u || i == 4u);
        let ring = 1.0 - smoothstep(0.0, line_w, abs(r - ring_radii[i]));
        col += COL_STEEL * ring * select(0.24, 0.46, i == 2u || i == 4u);
    }

    // Rotating segmented tactical arcs
    let arc1_mask = step(0.18, sin((angle + t * 0.55 + sv.x * TAU) * 3.0));
    let arc2_mask = step(0.26, cos((angle - t * 0.40 + sv.y * TAU) * 4.0));
    let arc1 = (1.0 - smoothstep(0.0, px * 1.9, abs(r - 0.225))) * arc1_mask;
    let arc2 = (1.0 - smoothstep(0.0, px * 1.6, abs(r - 0.315))) * arc2_mask;
    col += COL_ICE_BLUE * arc1 * (0.68 + mid * 0.35) + COL_STEEL * arc2 * 0.55;

    // 60-tick azimuth compass bezel
    let tick_phase = fract(((angle + PI) / TAU) * 60.0) - 0.5;
    let major_phase = fract(((angle + PI) / TAU) * 12.0) - 0.5;
    let is_tick = 1.0 - smoothstep(0.04, 0.13, abs(tick_phase));
    let is_major = 1.0 - smoothstep(0.02, 0.06, abs(major_phase));
    let tick_band = smoothstep(0.395, 0.40, r) * (1.0 - smoothstep(0.415 + 0.014 * is_major, 0.42 + 0.014 * is_major, r));
    col += COL_PLATINUM * is_tick * tick_band * (0.28 + 0.45 * is_major);

    // Orthogonal hairlines
    let ch_mask = smoothstep(0.04, 0.06, r) * (1.0 - smoothstep(0.45, 0.47, r));
    let ch_x = (1.0 - smoothstep(0.0, px * 0.95, abs(p.x))) * ch_mask;
    let ch_y = (1.0 - smoothstep(0.0, px * 0.95, abs(p.y))) * ch_mask;
    col += COL_STEEL * (ch_x + ch_y) * 0.24;

    // Rotating Lidar Sweep Vector
    let sweep = fract(t * 0.38 + sv.z) * TAU - PI;
    let delta = fract((sweep - angle) / TAU);
    let inside = 1.0 - smoothstep(0.445, 0.455, r);
    let trail = pow(max(1.0 - delta, 0.0), 8.0) * inside;
    let leading = exp(-delta * 150.0) * inside;
    col += COL_STEEL * trail * (0.58 + mid * 0.38);
    col += COL_PLATINUM * leading * 1.15;

    // Beat-synced crisp expanding ring
    let shock_r = fract(beat) * 0.46;
    let shock_fade = pow(max(1.0 - fract(beat), 0.0), 1.5);
    let shock = (1.0 - smoothstep(0.0, px * 2.0, abs(r - shock_r))) * shock_fade;
    col += accent * shock * (0.95 + low * 0.45);

    // Asymmetric tactical target lock blips (varied by seed, always asymmetric for mirror_x)
    let rot_t = sv.x * 1.9 * has_seed;
    let targets = array<vec2<f32>, 3>(
        rot2(vec2<f32>(0.21, -0.13), rot_t),
        rot2(vec2<f32>(-0.26, 0.16), rot_t),
        rot2(vec2<f32>(0.08, 0.28), rot_t)
    );
    for (var i: u32 = 0u; i < 3u; i = i + 1u) {
        let tp = p - targets[i];
        let td = length(tp);
        let t_ang = atan2(targets[i].y, targets[i].x);
        let t_delta = fract((sweep - t_ang) / TAU);
        let t_lit = 0.22 + 0.92 * pow(max(1.0 - t_delta, 0.0), 4.0);
        let dot_c = exp(-td * 120.0) * 1.05;
        let ring_t = (1.0 - smoothstep(0.0, px * 1.15, abs(td - 0.022))) * 0.80;
        col += COL_AMBER * (dot_c + ring_t) * t_lit * (0.75 + high * 0.35);
    }

    col += COL_PLATINUM * exp(-r * 105.0) * (0.85 + beat_env * 0.45);
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 4: TestBars — Authentic Broadcast REC.709 / EBU HD Technical Calibration Card ----------

fn shader_test_bars(uv: vec2<f32>, t: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let px = px_scale();
    var col = COL_VOID;

    // Subtle dark broadcast technical bezel framing the 75% REC.709 chart
    let in_chart = step(0.03, uv.x) * step(uv.x, 0.97) * step(0.04, uv.y) * step(uv.y, 0.96);
    if (in_chart < 0.5) {
        let border = 1.0 - smoothstep(0.0, px * 1.2, abs(max(abs(uv.x - 0.5) - 0.47, abs(uv.y - 0.5) - 0.46)));
        return COL_VOID + COL_SLATE * 0.85 + COL_STEEL * border * 0.28;
    }

    let cu = (uv.x - 0.03) / 0.94;
    let cv = (uv.y - 0.04) / 0.92;
    let raw_idx = clamp(i32(floor(cu * 7.0)), 0, 6);
    // Variant seed can reverse or shift bar order into EBU/SMPTE technical permutations
    let bar_idx = select(raw_idx, 6 - raw_idx, has_seed > 0.5 && sv.x > 0.5);

    // Authentic desaturated 75% studio broadcast luminance bars (Sony BVM calibration feel, never garish neon!)
    var top_bar = vec3<f32>(0.36, 0.37, 0.39); // 75% studio white/gray
    if (bar_idx == 1)      { top_bar = vec3<f32>(0.34, 0.32, 0.11); } // Muted studio yellow
    else if (bar_idx == 2) { top_bar = vec3<f32>(0.11, 0.30, 0.33); } // Muted studio cyan
    else if (bar_idx == 3) { top_bar = vec3<f32>(0.11, 0.29, 0.14); } // Muted studio green
    else if (bar_idx == 4) { top_bar = vec3<f32>(0.30, 0.12, 0.29); } // Muted studio magenta
    else if (bar_idx == 5) { top_bar = vec3<f32>(0.33, 0.11, 0.12); } // Muted studio red
    else if (bar_idx == 6) { top_bar = vec3<f32>(0.11, 0.14, 0.34); } // Muted studio blue

    var mid_bar = vec3<f32>(0.025, 0.028, 0.035);
    if (bar_idx == 0)      { mid_bar = vec3<f32>(0.11, 0.14, 0.34); }
    else if (bar_idx == 2) { mid_bar = vec3<f32>(0.30, 0.12, 0.29); }
    else if (bar_idx == 4) { mid_bar = vec3<f32>(0.11, 0.30, 0.33); }
    else if (bar_idx == 6) { mid_bar = vec3<f32>(0.36, 0.37, 0.39); }

    if (cv < 0.66) {
        col = top_bar;
    } else if (cv < 0.74) {
        col = mid_bar;
    } else {
        if (cu < 0.18) {
            col = vec3<f32>(0.025, 0.075, 0.155); // -I studio sub-reference
        } else if (cu < 0.38) {
            col = vec3<f32>(0.58, 0.59, 0.61); // 100% studio reference white
        } else if (cu < 0.74) {
            let ramp = (cu - 0.38) / 0.36;
            let luma = 0.02 + ramp * 0.48;
            col = vec3<f32>(luma, luma, luma * 1.02);
        } else {
            // Crisp dark PLUGE steps (-2% / 0% / +4%)
            let sub = (cu - 0.74) / 0.26;
            if (sub < 0.33)      { col = vec3<f32>(0.005); }
            else if (sub < 0.66) { col = vec3<f32>(0.018); }
            else                 { col = vec3<f32>(0.048); }
        }
    }

    // Subtle hairline REC.709 aspect reticle & safe-title brackets
    let p = to_centered_aspect(uv);
    let r = length(p);
    let ret_r = 0.29 - 0.04 * sv.y * has_seed;
    let circle_outer = 1.0 - smoothstep(0.0, px * 1.25, abs(r - ret_r));
    let circle_inner = 1.0 - smoothstep(0.0, px * 0.95, abs(r - ret_r * 0.5));
    let cross_h = (1.0 - smoothstep(0.0, px * 0.95, abs(p.y))) * step(abs(p.x), 0.38);
    let cross_v = (1.0 - smoothstep(0.0, px * 0.95, abs(p.x))) * step(abs(p.y), 0.36);

    let safe_90 = max(abs(uv.x - 0.5) - 0.43, abs(uv.y - 0.5) - 0.42);
    let safe_80 = max(abs(uv.x - 0.5) - 0.38, abs(uv.y - 0.5) - 0.37);
    let box_90 = 1.0 - smoothstep(0.0, px * 1.0, abs(safe_90));
    let box_80 = 1.0 - smoothstep(0.0, px * 0.85, abs(safe_80));

    let overlay = clamp(
        circle_outer * 0.75 + circle_inner * 0.45 + (cross_h + cross_v) * 0.55 + box_90 * 0.45 + box_80 * 0.28,
        0.0,
        1.0
    );
    col = mix(col, COL_PLATINUM, overlay * 0.72);

    // Subtle sync beacon dot
    let pulse = 0.45 + 0.55 * sin(t * 4.0 + sv.z * TAU);
    let dot_mask = 1.0 - smoothstep(0.008, 0.014, r);
    col = mix(col, mix(COL_TERRA, COL_PLATINUM, pulse), dot_mask);
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 5: StageGrid — Brutalist Architectural Perspective Grid & Light Columns ----------

fn shader_stage_grid(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let horizon = 0.42 + (sv.y - 0.5) * 0.08 * has_seed;
    let p_raw = to_centered_aspect(uv);
    let p = rot2(p_raw, (sv.x - 0.5) * 0.14 * has_seed);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.4);
    let px = px_scale();
    let accent = studio_accent(0.70 - 0.35 * sv.w * has_seed);

    if (uv.y <= horizon) {
        let sky_dist = max(horizon - uv.y, 0.0);
        var sky = COL_VOID;
        let col_freq = 2.4 + 0.8 * sv.z * has_seed;
        let pillar_x = abs(fract(p.x * col_freq + 0.5) - 0.5);
        let pillar_col = exp(-pillar_x * 32.0) * exp(-sky_dist * 4.8) * (0.20 + 0.30 * mid);
        let pillar_edge = (1.0 - smoothstep(0.0, px * 3.5, pillar_x * 0.4)) * exp(-sky_dist * 6.5) * 0.20;
        sky += COL_STEEL * pillar_col + COL_ICE_BLUE * pillar_edge;
        let h_line = exp(-sky_dist * 160.0) * (0.70 + low * 0.40);
        sky += mix(COL_ICE_BLUE, COL_PLATINUM, 0.55) * h_line;
        return max(sky, vec3<f32>(0.0));
    }

    let depth = max(uv.y - horizon, 0.005);
    let gx = (p.x / depth) * (0.52 + 0.16 * sv.z * has_seed) + (sv.x - 0.5) * 0.6 * has_seed;
    let gz = (0.36 / depth) + t * 1.35;

    let fx_maj = abs(fract(gx) - 0.5);
    let fz_maj = abs(fract(gz) - 0.5);
    let fx_min = abs(fract(gx * 4.0) - 0.5);
    let fz_min = abs(fract(gz * 4.0) - 0.5);

    let aa = 0.016 + 0.020 * (1.0 - smoothstep(0.0, 0.25, depth));
    let maj_x = 1.0 - smoothstep(0.010, 0.010 + aa, fx_maj);
    let maj_z = 1.0 - smoothstep(0.012, 0.012 + aa, fz_maj);
    let maj_grid = max(maj_x, maj_z);

    let min_x = 1.0 - smoothstep(0.014, 0.042, fx_min);
    let min_z = 1.0 - smoothstep(0.014, 0.042, fz_min);
    let min_grid = max(min_x, min_z);

    let fog = smoothstep(0.005, 0.22, depth);
    var col = COL_VOID;

    col += COL_SLATE * min_grid * fog * 0.65;
    let wire_col = mix(COL_STEEL, COL_ICE_BLUE, clamp(0.30 + mid * 0.45, 0.0, 1.0));
    col += wire_col * maj_grid * fog * (0.78 + 0.30 * beat_env);

    let wave_z = exp(-abs(fract(gz * 0.16 - beat * 0.5) - 0.5) * 18.0);
    col += accent * maj_grid * wave_z * fog * (0.70 + low * 0.45);

    let node_d = length(vec2<f32>(fx_maj, fz_maj));
    col += COL_PLATINUM * exp(-node_d * 24.0) * fog * (0.28 + high * 0.45 + beat_env * 0.35);
    col += COL_ICE_BLUE * exp(-depth * 120.0) * 0.55;
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 6: ObsidianMonolith — Brutalist 3D Architectural Sculpture & Volumetric Light Blade ----------

fn map_monolith(q_in: vec3<f32>, t: f32, beat_env: f32, low: f32, sv: vec4<f32>, has_seed: f32) -> vec2<f32> {
    var q = q_in;
    q.y -= sin(t * 0.72 + sv.x * 2.0) * 0.045;
    let base_yaw = (sv.x - 0.5) * 1.35 * has_seed;
    let xz = rot2(q.xz, t * 0.22 + base_yaw);
    q = vec3<f32>(xz.x, q.y, xz.y);
    let tilt = (sv.y - 0.5) * 0.22 * has_seed + 0.06 * sin(t * 0.45);
    let xy = rot2(q.xy, tilt);
    q = vec3<f32>(xy.x, xy.y, q.z);

    // Primary chamfered brutalist monolithic slab with clean recessed architectural portal
    let d_body = sd_box3(q, vec3<f32>(0.34, 0.76, 0.15)) - 0.018;
    let slot_y = 0.06 + (sv.z - 0.5) * 0.14 * has_seed;
    let d_slot = sd_box3(q - vec3<f32>(0.0, slot_y, 0.0), vec3<f32>(0.11, 0.38, 0.28));
    let d_main = max(d_body, -d_slot);

    // Flanking architectural stepped fin / cantilevered monolith slab
    let fin_x = 0.54 + 0.08 * sv.z * has_seed;
    let fin_y = 0.14 * sin(t * 0.65 + sv.y * 3.0);
    let d_fin_r = sd_box3(q - vec3<f32>(fin_x, fin_y, -0.06), vec3<f32>(0.065, 0.48, 0.11)) - 0.010;
    let d_fin_l = sd_box3(q - vec3<f32>(-fin_x, -fin_y * 0.7, 0.08), vec3<f32>(0.055, 0.34, 0.09)) - 0.010;

    let d_total = min(d_main, min(d_fin_r, d_fin_l));

    // Ultra-restrained architectural reveal seam inside the portal and horizontal datum
    let portal_rim = 1.0 - smoothstep(0.004, 0.016, abs(d_slot));
    let datum_cut = 1.0 - smoothstep(0.003, 0.013, abs(q.y - (slot_y - 0.24 - 0.03 * low)));
    let glow_mask = clamp((portal_rim * 0.75 + datum_cut * 0.55) * (0.65 + 0.45 * beat_env), 0.0, 1.3);
    return vec2<f32>(d_total, glow_mask);
}

fn calc_monolith_normal(p: vec3<f32>, t: f32, beat_env: f32, low: f32, sv: vec4<f32>, has_seed: f32) -> vec3<f32> {
    let e = 0.0028;
    let d0 = map_monolith(p + vec3<f32>(e, -e, -e), t, beat_env, low, sv, has_seed).x;
    let d1 = map_monolith(p + vec3<f32>(-e, -e, e), t, beat_env, low, sv, has_seed).x;
    let d2 = map_monolith(p + vec3<f32>(-e, e, -e), t, beat_env, low, sv, has_seed).x;
    let d3 = map_monolith(p + vec3<f32>(e, e, e), t, beat_env, low, sv, has_seed).x;
    return normalize(
        vec3<f32>(1.0, -1.0, -1.0) * d0
        + vec3<f32>(-1.0, -1.0, 1.0) * d1
        + vec3<f32>(-1.0, 1.0, -1.0) * d2
        + vec3<f32>(1.0, 1.0, 1.0) * d3
    );
}

fn shader_obsidian_monolith(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.4);

    let cam_elev = 0.14 + (sv.y - 0.5) * 0.22 * has_seed;
    let ro = vec3<f32>(0.0, cam_elev, -3.05);
    let rd = normalize(vec3<f32>(p.x, -p.y - 0.04, 1.68));

    // Deep obsidian backdrop + subtle volumetric architectural light blade cutting behind the monolith
    var col = COL_VOID;
    let beam_tilt = rot2(p - vec2<f32>((sv.x - 0.5) * 0.24 * has_seed, 0.0), 0.24 - 0.48 * sv.z * has_seed);
    let back_blade = exp(-abs(beam_tilt.x) * 11.5) * exp(-abs(p.y) * 1.4);
    let back_core = exp(-abs(beam_tilt.x) * 42.0) * exp(-abs(p.y) * 1.9);
    let back_col = mix(COL_STEEL, COL_TERRA, 0.28 + 0.35 * sv.w * has_seed);
    col += back_col * back_blade * (0.28 + 0.18 * mid);
    col += COL_PLATINUM * back_core * (0.22 + 0.15 * beat_env);

    // Analytic reflective obsidian floor at y = -0.88
    var t_floor = 100.0;
    if (rd.y < -0.001) {
        let tf = (-0.88 - ro.y) / rd.y;
        if (tf > 0.0 && tf < 18.0) {
            t_floor = tf;
        }
    }

    // Raymarch monolith cluster with analytic bounding-sphere culling (<= 24 steps)
    let b_sph = dot(ro, rd);
    let c_sph = dot(ro, ro) - 1.15 * 1.15;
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
            let res = map_monolith(pos, t, beat_env, low, sv, has_seed);
            min_d = min(min_d, res.x);
            if (res.x < 0.003) {
                hit = true;
                hit_glow = res.y;
                break;
            }
            t_ray += res.x * 0.94;
        }
    }

    if (hit) {
        let hp = ro + rd * t_ray;
        let n = calc_monolith_normal(hp, t, beat_env, low, sv, has_seed);
        let v = -rd;
        let fresnel = pow(max(1.0 - max(dot(n, v), 0.0), 0.0), 3.6);

        // Dramatic architectural dual-light rig: warm tungsten/terracotta rim + cool steel-blue studio fill
        let warm_dir = normalize(vec3<f32>(0.85, 0.42 + 0.35 * sv.w, -0.32));
        let cool_dir = normalize(vec3<f32>(-0.82, 0.58, -0.38));
        let h_warm = normalize(warm_dir + v);
        let h_cool = normalize(cool_dir + v);

        let diff_c = max(dot(n, cool_dir), 0.0);
        let diff_w = max(dot(n, warm_dir), 0.0);
        let spec_w = pow(max(dot(n, h_warm), 0.0), 38.0);
        let spec_c = pow(max(dot(n, h_cool), 0.0), 28.0);
        let micro_spec = pow(max(dot(n, h_warm), 0.0), 110.0);

        // Deep matte obsidian base + sculptural rim contrast
        var surf = COL_VOID * 1.4 + COL_SLATE * (diff_c * 0.45 + diff_w * 0.25);
        surf += COL_TERRA * (spec_w * 1.15 + fresnel * 1.20 * max(0.0, n.x + 0.35));
        surf += COL_ICE_BLUE * (spec_c * 0.95 + fresnel * 1.10 * max(0.0, -n.x + 0.35));
        surf += COL_PLATINUM * micro_spec * 0.95;

        // Restrained recessed architectural reveal light
        let reveal_col = mix(COL_AMBER, COL_ICE_BLUE, step(0.0, hp.x));
        surf += reveal_col * hit_glow * (0.95 + high * 0.40);
        col = surf;
    } else if (t_floor < 18.0) {
        // Softly reflective dark obsidian floor (grazing beam bounce + subtle silhouette AO)
        let fp = ro + rd * t_floor;
        let fog = exp(-t_floor * 0.25);
        let refl_blade = exp(-abs(fp.x - (sv.x - 0.5) * 0.35 * has_seed) * 2.2) * exp(-abs(fp.z) * 0.55);
        let floor_fresnel = pow(max(1.0 - abs(rd.y), 0.0), 3.0);
        col += COL_SLATE * floor_fresnel * fog * 0.45;
        col += mix(COL_STEEL, COL_TERRA, 0.38 + 0.25 * sin(fp.x * 1.8 + t * 0.4)) * refl_blade * fog * (0.42 + beat_env * 0.28);
    }

    // Subtle atmospheric edge rim bloom around monolith silhouette
    if (!hit) {
        col += mix(COL_ICE_BLUE, COL_TERRA, 0.35) * exp(-min_d * 32.0) * (0.20 + beat_env * 0.16);
    }

    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 7: LiquidChrome — C4D / Octane Sculpted Liquid Mercury & Brushed Titanium Topography ----------

fn liquid_height(p_in: vec2<f32>, t: f32, low: f32, sv: vec4<f32>, has_seed: f32) -> f32 {
    let p = rot2(p_in, (sv.x - 0.5) * 2.1 * has_seed);
    let freq = 2.15 + 0.75 * sv.y * has_seed;
    let warp = vec2<f32>(
        sin(p.y * 2.6 + t * 0.42 + sv.z * 3.1) * 0.48 + (fbm2(p * 1.35 + vec2<f32>(t * 0.13, -t * 0.09)) - 0.5) * 0.62,
        cos(p.x * 2.4 - t * 0.36 + sv.w * 2.7) * 0.48 + (fbm2(p * 1.35 + vec2<f32>(3.7, -2.1) - vec2<f32>(t * 0.10, -t * 0.14)) - 0.5) * 0.62
    );
    let q = p * freq + warp * (0.95 + low * 0.25);
    let swell1 = sin(q.x * 2.1 + cos(q.y * 1.7 + t * 0.32) * 1.35);
    let swell2 = cos(q.y * 2.3 - sin(q.x * 1.5 - t * 0.26) * 1.20);
    let swell3 = (fbm2(q * 1.10 + vec2<f32>(t * 0.12, t * 0.08)) - 0.5) * 1.45;
    return 0.48 * swell1 + 0.38 * swell2 + 0.46 * swell3;
}

fn shader_liquid_chrome(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.4);
    let eps = 0.011;

    let h0 = liquid_height(p, t, low, sv, has_seed);
    let hx = liquid_height(p + vec2<f32>(eps, 0.0), t, low, sv, has_seed);
    let hy = liquid_height(p + vec2<f32>(0.0, eps), t, low, sv, has_seed);

    let grad = vec2<f32>(h0 - hx, h0 - hy) / eps;
    // Strong sculpted curvature so softbox strips flow smoothly across the full 16:9 frame
    let n = normalize(vec3<f32>(grad.x * 0.56, -grad.y * 0.56, 1.0));
    let v = normalize(vec3<f32>(-p.x * 0.28, p.y * 0.28, 1.0));
    let r_vec = reflect(-v, n);

    let ndotv = max(dot(n, v), 0.0);
    let fresnel = pow(max(1.0 - ndotv, 0.0), 2.2);

    // 3 Directional Studio Softbox Strip Reflections (overhead platinum, left steel-blue rim, right warm champagne/terracotta)
    let key_elev = 0.52 + (sv.y - 0.5) * 0.32 * has_seed;
    let l_top = normalize(vec3<f32>(-0.18 + (sv.x - 0.5) * 0.4 * has_seed, key_elev, 0.78));
    let l_left = normalize(vec3<f32>(-0.82, 0.22, 0.52));
    let l_right = normalize(vec3<f32>(0.80, -0.18, 0.57));

    // Smooth studio dome reflection + elongated overhead softbox strip
    let dome_env = smoothstep(-0.55, 0.75, r_vec.y);
    let strip_top = exp(-abs(r_vec.y - 0.42 - 0.14 * sv.z * has_seed) * 5.2) * smoothstep(-0.35, 0.65, r_vec.z);
    let strip_left = exp(-abs(dot(r_vec, l_left) - 0.68) * 5.8);
    let strip_right = exp(-abs(dot(r_vec, l_right) - 0.70) * 6.2);

    let diff_top = pow(max(dot(n, l_top), 0.0), 3.0);
    let spec_top = pow(max(dot(r_vec, l_top), 0.0), 18.0);
    let tight_spec = pow(max(dot(r_vec, l_top), 0.0), 72.0);
    let rim_left = pow(max(dot(n, l_left), 0.0), 5.0);
    let key_right = pow(max(dot(n, l_right), 0.0), 6.0);

    // Subtle brushed titanium / liquid mercury anisotropic grain
    let brush = 0.91 + 0.09 * sin((p.x * n.y - p.y * n.x) * 75.0 + h0 * 3.0);
    let ridge_crest = smoothstep(-0.25, 0.85, h0);

    let warm_shift = sv.w * has_seed;
    let warm_champagne = mix(COL_PLATINUM, COL_TERRA, 0.52 + 0.22 * warm_shift);
    let cool_rim_col = mix(COL_STEEL, COL_ICE_BLUE, 0.55 - 0.20 * warm_shift);

    // Brushed titanium & obsidian mercury base (rich tonal range, zero harsh binary blobs!)
    var col = vec3<f32>(0.022, 0.026, 0.038) * (0.75 + 0.50 * ridge_crest);
    col += mix(COL_SLATE, COL_STEEL * 0.42, dome_env) * (0.85 + 0.25 * mid);
    col += mix(COL_STEEL, COL_PLATINUM, 0.55) * diff_top * (0.48 + 0.16 * beat_env) * brush;
    col += COL_PLATINUM * (strip_top * 0.58 + spec_top * 0.62) * brush;
    col += COL_WHITE * tight_spec * (0.75 + 0.25 * high);
    col += cool_rim_col * (rim_left * 0.52 + strip_left * 0.44) * (0.85 + 0.20 * mid);
    col += warm_champagne * (key_right * 0.50 + strip_right * 0.46) * (0.85 + 0.22 * low + 0.18 * beat_env);
    col += mix(COL_PLATINUM, cool_rim_col, 0.35) * fresnel * (0.48 + 0.22 * dome_env);

    let vig = 1.0 - smoothstep(0.65, 1.25, length(p)) * 0.36;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 8: HyperTunnel — Matte-Dark Brutalist Architectural Corridor & Recessed LED Strips ----------

fn sd_corridor(p_in: vec2<f32>, aspect_corridor: f32) -> f32 {
    let p = vec2<f32>(abs(p_in.x), abs(p_in.y) * aspect_corridor);
    let oct = max(p.x, p.y);
    let diag = 0.70710678 * (p.x + p.y);
    return max(oct, diag);
}

fn shader_hyper_tunnel(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.5);

    let cam_sway = vec2<f32>(0.055 * sin(t * 0.55 + sv.x * 2.0), 0.045 * cos(t * 0.45 + sv.y * 2.0));
    let ro = vec3<f32>(cam_sway.x, cam_sway.y, t * 2.35);
    var rd = normalize(vec3<f32>(p.x, -p.y, 1.32));
    let roll = (sv.z - 0.5) * 0.65 * has_seed + 0.12 * sin(t * 0.32);
    let rd_xy = rot2(rd.xy, roll);
    rd = vec3<f32>(rd_xy.x, rd_xy.y, rd.z);

    let corr_aspect = 1.0 + (sv.y - 0.5) * 0.34 * has_seed;
    let twist_rate = 0.07 + 0.08 * sv.x * has_seed;

    var t_ray = 0.2;
    var col = COL_VOID;
    var min_rib_dist = 10.0;

    for (var i: u32 = 0u; i < 24u; i = i + 1u) {
        let pos = ro + rd * t_ray;
        let twist = rot2(pos.xy - cam_sway * 0.5, pos.z * twist_rate + 0.18 * sin(t * 0.3));
        let oct_r = sd_corridor(twist, corr_aspect);

        let z_cell = fract(pos.z * 0.62) - 0.5;
        let rib_indent = 0.085 * exp(-abs(z_cell) * 18.0);
        let tunnel_r = 0.90 - rib_indent - 0.025 * low * sin(pos.z * 1.4);
        let d_wall = tunnel_r - oct_r;

        min_rib_dist = min(min_rib_dist, abs(d_wall) + abs(z_cell) * 0.38);

        if (d_wall < 0.009 || t_ray > 10.5) {
            let z_fog = exp(-t_ray * 0.26);
            // Crisp razor-thin recessed architectural LED strips along ribs & corners
            let led_strip = exp(-abs(z_cell) * 52.0);
            let chase = exp(-abs(fract(pos.z * 0.16 - beat * 0.5) - 0.5) * 22.0);
            let corner_line = exp(-abs(abs(twist.x) - abs(twist.y) * corr_aspect) * 32.0);

            // Matte dark brutalist concrete/obsidian panels
            let panel_shade = 0.45 + 0.35 * exp(-abs(z_cell) * 6.0);
            var wall_col = COL_VOID + COL_SLATE * panel_shade;
            let strip_tint = mix(COL_PLATINUM, COL_ICE_BLUE, 0.35);
            let accent = studio_accent(0.75 - 0.40 * sv.w * has_seed);

            wall_col += strip_tint * led_strip * (1.05 + mid * 0.35);
            wall_col += COL_STEEL * corner_line * (0.32 + high * 0.25);
            wall_col += accent * chase * led_strip * (1.15 + beat_env * 0.65);
            wall_col += COL_WHITE * pow(led_strip, 2.5) * 0.55;
            col = wall_col * z_fog;
            break;
        }
        t_ray += max(d_wall * 0.85, 0.055);
    }

    let center_d = length(p);
    col += COL_SLATE * exp(-center_d * 5.0) * 0.35;
    col += COL_ICE_BLUE * exp(-min_rib_dist * 24.0) * (0.16 + beat_env * 0.14);
    return max(col, vec3<f32>(0.0));
}

// ---------- Shader 9: LaserLattice — Restrained Architectural Volumetric Laser Cage ----------

fn shader_laser_lattice(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.3);
    let rd = normalize(vec3<f32>(p.x + (sv.x - 0.5) * 0.22 * has_seed, -p.y + (sv.y - 0.5) * 0.16 * has_seed, 1.48));

    var col = COL_VOID;
    let accent = studio_accent(0.72 - 0.35 * sv.w * has_seed);

    for (var i: u32 = 0u; i < 5u; i = i + 1u) {
        let fi = f32(i);
        let z_plane = 1.15 + fi * 0.48;
        let hit_xy = (rd.xy / rd.z) * z_plane;

        let spin = t * (0.22 + 0.04 * fi) * select(-1.0, 1.0, (i & 1u) == 0u) + sv.z * 1.4 * fi * has_seed;
        let gp = rot2(hit_xy, spin) * (2.1 + 0.35 * sv.y * has_seed + 0.18 * low);

        let gx = abs(fract(gp.x) - 0.5);
        let gy = abs(fract(gp.y) - 0.5);
        let gd = abs(fract((gp.x + gp.y) * 0.7071) - 0.5);

        let strut_o = min(gx, gy);
        let beam_o = exp(-strut_o * (105.0 - 10.0 * fi)) * (0.85 + mid * 0.35);
        let beam_d = exp(-gd * 115.0) * (0.45 + high * 0.35);
        let node = exp(-length(vec2<f32>(gx, gy)) * 28.0) * (0.55 + beat_env * 0.50);

        let depth_atten = exp(-fi * 0.32) * smoothstep(2.3, 0.3, length(hit_xy));
        let layer_col = mix(COL_ICE_BLUE, COL_STEEL, fi / 4.0);
        col += layer_col * beam_o * depth_atten * 0.72;
        col += accent * beam_d * depth_atten * 0.40;
        col += COL_PLATINUM * node * depth_atten * 0.75;
    }

    let vig = 1.0 - smoothstep(0.45, 1.05, length(p)) * 0.55;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 10: CausticGlass — Razor-Sharp Delicate Refractive Glass Caustic Filaments ----------

fn caustic_filaments(p_in: vec2<f32>, t: f32, low: f32, sv: vec4<f32>, has_seed: f32) -> vec2<f32> {
    let base_rot = (sv.x - 0.5) * 2.2 * has_seed;
    let p_rot = rot2(p_in, base_rot);
    var p = p_rot * (2.6 + 0.65 * sv.y * has_seed) + vec2<f32>(0.7 + sv.z * 2.4, -0.5 + sv.w * 1.8);

    // Smooth refractive domain fold (2 gentle iterations, zero noisy blowout)
    for (var i: u32 = 0u; i < 2u; i = i + 1u) {
        let fi = f32(i);
        let ti = t * (0.42 - 0.11 * fi);
        p += vec2<f32>(
            cos(ti - p.y * 1.15) + sin(ti * 0.7 + p.x * 0.95),
            sin(ti - p.x * 1.15) + cos(ti * 0.7 - p.y * 0.95)
        ) * (0.42 + 0.06 * low);
    }

    // Two orthogonal/skewed zero-crossing wave filaments — crisp thin threads in deep void!
    let w1 = abs(sin(p.x * 1.35 + t * 0.35) + cos(p.y * 1.35 - t * 0.28));
    let w2 = abs(sin((p.x - p.y) * 0.95 - t * 0.24) - cos((p.x + p.y) * 0.95 + t * 0.21));
    let fil1 = exp(-w1 * 18.0);
    let fil2 = exp(-w2 * 22.0);
    let primary = max(fil1, fil2 * 0.82);
    let intersection = fil1 * fil2;
    return vec2<f32>(primary, intersection);
}

fn shader_caustic_glass(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let p = to_centered_aspect(uv);
    let r = length(p);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.4);

    let disp_dir = normalize(p + vec2<f32>(0.003, -0.002));
    let disp = (0.009 + 0.008 * high + 0.004 * beat_env) * (0.35 + r);

    // Subtle spectral prism dispersion across R / G / B filament crests
    let c_r = caustic_filaments(p + disp_dir * disp, t, low, sv, has_seed);
    let c_g = caustic_filaments(p, t + 0.015, low, sv, has_seed);
    let c_b = caustic_filaments(p - disp_dir * disp, t + 0.030, low, sv, has_seed);

    // Deep #040508 obsidian void — NEVER milky or washed out!
    var col = COL_VOID;
    // Ultra-faint sapphire refraction aura strictly hugged around filaments
    col += COL_STEEL * c_g.x * 0.16 * (1.0 + 0.25 * mid);

    // Delicate spectral ice-blue & warm amber/terracotta dispersion edges
    let ice_edge = max(c_b.x - c_g.x * 0.45, 0.0);
    let warm_edge = max(c_r.x - c_g.x * 0.45, 0.0);
    col += COL_ICE_BLUE * (c_b.x * 0.58 + ice_edge * 0.85);
    col += mix(COL_TERRA, COL_AMBER, 0.4) * (c_r.x * 0.26 + warm_edge * 1.15);

    // Razor-sharp platinum-white filament spines and caustic focal nodes
    let spine = pow(max(c_g.x, 0.0), 2.1);
    col += COL_PLATINUM * spine * (0.78 + 0.22 * beat_env);
    col += COL_WHITE * c_g.y * (0.85 + 0.35 * high);

    let vig = 1.0 - smoothstep(0.52, 1.08, r) * 0.55;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader 11: KineticRibbon — C4D / Octane Sculptural Satin Metallic Ribbon ----------

fn map_ribbon(q_in: vec3<f32>, t: f32, low: f32, mid: f32, sv: vec4<f32>, has_seed: f32) -> f32 {
    let base_yaw = (sv.x - 0.5) * 2.2 * has_seed;
    let xz = rot2(q_in.xz, t * 0.36 + base_yaw);
    let q = vec3<f32>(xz.x, q_in.y, xz.y);

    let ang = atan2(q.z, select(q.x, 1e-6, abs(q.x) < 1e-6 && abs(q.z) < 1e-6));
    let lobe_f = 2.0 + floor(sv.z * 2.0) * has_seed;
    let major_r = 0.62 + 0.065 * sin(ang * lobe_f + t * 0.95) * (0.7 + low * 0.45);
    let wave_y = 0.18 * sin(ang * 3.0 - t * 1.15 + sv.y * 2.5) * (0.75 + mid * 0.40);

    let local_p = vec2<f32>(length(q.xz) - major_r, q.y - wave_y);
    let twist_rate = 2.5 + (sv.y - 0.5) * 1.5 * has_seed;
    let twisted = rot2(local_p, ang * twist_rate + t * 0.85);

    let d_rect = abs(twisted) - vec2<f32>(0.132, 0.020);
    return (length(max(d_rect, vec2<f32>(0.0))) + min(max(d_rect.x, d_rect.y), 0.0) - 0.008) * 0.68;
}

fn calc_ribbon_normal(p: vec3<f32>, t: f32, low: f32, mid: f32, sv: vec4<f32>, has_seed: f32) -> vec3<f32> {
    let e = 0.003;
    let d0 = map_ribbon(p + vec3<f32>(e, -e, -e), t, low, mid, sv, has_seed);
    let d1 = map_ribbon(p + vec3<f32>(-e, -e, e), t, low, mid, sv, has_seed);
    let d2 = map_ribbon(p + vec3<f32>(-e, e, -e), t, low, mid, sv, has_seed);
    let d3 = map_ribbon(p + vec3<f32>(e, e, e), t, low, mid, sv, has_seed);
    return normalize(
        vec3<f32>(1.0, -1.0, -1.0) * d0
        + vec3<f32>(-1.0, -1.0, 1.0) * d1
        + vec3<f32>(-1.0, 1.0, -1.0) * d2
        + vec3<f32>(1.0, 1.0, 1.0) * d3
    );
}

fn shader_kinetic_ribbon(uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    let sv = seed_params(seed);
    let has_seed = step(1e-4, abs(seed));
    let p = to_centered_aspect(uv);
    let beat_env = pow(max(1.0 - fract(beat), 0.0), 2.3);

    let cam_y = 0.24 + (sv.y - 0.5) * 0.30 * has_seed;
    let ro = vec3<f32>(0.0, cam_y, -2.38);
    let rd = normalize(vec3<f32>(p.x, -p.y - cam_y * 0.38, 1.65));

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
            let d = map_ribbon(pos, t, low, mid, sv, has_seed);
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
        let n = calc_ribbon_normal(hp, t, low, mid, sv, has_seed);
        let v = -rd;
        let fresnel = pow(max(1.0 - max(dot(n, v), 0.0), 0.0), 2.8);

        let key = normalize(vec3<f32>(-0.62, 0.78, -0.38));
        let rim = normalize(vec3<f32>(0.75, -0.38, 0.52));
        let h_key = normalize(key + v);

        let diff = max(dot(n, key), 0.0);
        let spec = pow(max(dot(n, h_key), 0.0), 42.0);
        let rim_l = pow(max(dot(n, rim), 0.0), 3.0);

        let warm_rim = mix(COL_TERRA, COL_AMBER, 0.35);
        col = COL_SLATE * (0.28 + diff * 0.75);
        col += mix(COL_STEEL, COL_ICE_BLUE, 0.45) * (fresnel * 1.05 + spec * 0.65);
        col += warm_rim * rim_l * (0.72 + beat_env * 0.45);
        col += COL_PLATINUM * pow(max(dot(n, h_key), 0.0), 120.0) * (0.95 + high * 0.45);
    } else {
        col += COL_STEEL * exp(-min_d * 24.0) * (0.20 + beat_env * 0.18);
    }

    let vig = 1.0 - smoothstep(0.5, 1.08, length(p)) * 0.45;
    return max(col * vig, vec3<f32>(0.0));
}

// ---------- Shader Dispatch, Compositing & Post-FX ----------

fn eval_shader(shader_id: u32, uv: vec2<f32>, t: f32, beat: f32, low: f32, mid: f32, high: f32, seed: f32) -> vec3<f32> {
    switch shader_id {
        case 0u:  { return shader_audio_fft(uv, t, beat, low, mid, high, seed); }
        case 1u:  { return shader_prism_beams(uv, t, beat, low, mid, high, seed); }
        case 2u:  { return shader_glitch_wave(uv, t, beat, low, mid, high, seed); }
        case 3u:  { return shader_pulse_scan(uv, t, beat, low, mid, high, seed); }
        case 4u:  { return shader_test_bars(uv, t, seed); }
        case 5u:  { return shader_stage_grid(uv, t, beat, low, mid, high, seed); }
        case 6u:  { return shader_obsidian_monolith(uv, t, beat, low, mid, high, seed); }
        case 7u:  { return shader_liquid_chrome(uv, t, beat, low, mid, high, seed); }
        case 8u:  { return shader_hyper_tunnel(uv, t, beat, low, mid, high, seed); }
        case 9u:  { return shader_laser_lattice(uv, t, beat, low, mid, high, seed); }
        case 10u: { return shader_caustic_glass(uv, t, beat, low, mid, high, seed); }
        case 11u: { return shader_kinetic_ribbon(uv, t, beat, low, mid, high, seed); }
        default:  { return shader_audio_fft(uv, t, beat, low, mid, high, seed); }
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

    if (u.fx_c.y > 0.5) {
        uv.x = 0.5 - abs(uv.x - 0.5);
    }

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

fn sample_layer_texture(idx: u32, luv: vec2<f32>) -> vec4<f32> {
    let cuv = clamp(luv, vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0));
    switch idx {
        case 0u: { return textureSampleLevel(layer_tex_0, layer_sampler, cuv, 0.0); }
        case 1u: { return textureSampleLevel(layer_tex_1, layer_sampler, cuv, 0.0); }
        case 2u: { return textureSampleLevel(layer_tex_2, layer_sampler, cuv, 0.0); }
        default: { return textureSampleLevel(layer_tex_3, layer_sampler, cuv, 0.0); }
    }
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

        if (layer.flags_u.x == 2u) {
            let texel = sample_layer_texture(i, luv);
            let tex_alpha = eff_alpha * texel.a;
            if (tex_alpha > 0.0001) {
                canvas = apply_blend(canvas, texel.rgb, tex_alpha, layer.flags_u.z);
            }
        } else {
            let layer_time = t + layer.xform_b.y * 4.0;
            let seed = layer.xform_b.w;
            let src = eval_shader(layer.flags_u.y, luv, layer_time, beat, low, mid, high, seed);
            canvas = apply_blend(canvas, src, eff_alpha, layer.flags_u.z);
        }
    }

    let t_mix = clamp(u.mix_ctrl.w, 0.0, 1.0);
    if (u.flags.z != 0u && t_mix > 0.0001) {
        let prev_col = eval_shader(u.flags.w, uv, t, beat, low, mid, high, 0.0);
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

    var stage_uv = in.uv;
    var edge_att = 1.0;

    if (u.warp_row0.w > 0.5) {
        let p = vec3<f32>(in.uv.x, in.uv.y, 1.0);
        let w_u = dot(u.warp_row0.xyz, p);
        let w_v = dot(u.warp_row1.xyz, p);
        let w_w = dot(u.warp_row2.xyz, p);
        if (w_w <= 1e-5) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
        stage_uv = vec2<f32>(w_u / w_w, w_v / w_w);
        if (stage_uv.x < 0.0 || stage_uv.x > 1.0 || stage_uv.y < 0.0 || stage_uv.y > 1.0) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }

        let gamma = max(u.warp_row1.w, 0.1);
        if (u.warp_edge.x > 0.0001) {
            edge_att *= pow(smoothstep(0.0, u.warp_edge.x, stage_uv.x), gamma);
        }
        if (u.warp_edge.y > 0.0001) {
            edge_att *= pow(smoothstep(0.0, u.warp_edge.y, 1.0 - stage_uv.x), gamma);
        }
        if (u.warp_edge.z > 0.0001) {
            edge_att *= pow(smoothstep(0.0, u.warp_edge.z, stage_uv.y), gamma);
        }
        if (u.warp_edge.w > 0.0001) {
            edge_att *= pow(smoothstep(0.0, u.warp_edge.w, 1.0 - stage_uv.y), gamma);
        }
    }

    var col = eval_composite(stage_uv);

    if (u.flags.y == 0u) {
        if (u.fx_a.z > 0.5 && u.fx_a.w > 0.001) {
            let dx = u.fx_a.w * u.resolution.z;
            let r_tap = eval_composite(stage_uv + vec2<f32>(dx, 0.0)).r;
            let b_tap = eval_composite(stage_uv - vec2<f32>(dx, 0.0)).b;
            col = vec3<f32>(r_tap, col.g, b_tap);
        }

        if (u.fx_c.z > 0.001) {
            let bloom = clamp(u.fx_c.z, 0.0, 2.5);
            let luma = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
            let knee = smoothstep(0.20, 1.15, luma);
            col += col * knee * bloom * 1.10;
            col += mix(COL_STEEL, COL_ICE_BLUE, 0.5) * pow(max(luma, 0.0), 1.45) * bloom * 0.12;
        }

        if (u.fx_a.x > 0.5) {
            let luma = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
            col = mix(vec3<f32>(luma), col, clamp(u.fx_a.y, 0.0, 3.0));
        }

        if (u.fx_b.x > 0.5) {
            let d = length(stage_uv - vec2<f32>(0.5, 0.5)) * 1.41421356;
            let rad = clamp(u.fx_b.y, 0.1, 2.0);
            let vig = 1.0 - smoothstep(rad * 0.45, rad * 1.15, d);
            col *= clamp(vig, 0.0, 1.0);
        }

        if (u.fx_b.z > 0.5) {
            let rate = max(u.fx_b.w, 1.0);
            let duty = fract(u.time_fft.x * rate);
            if (duty < 0.18) {
                let flash = 1.0 - (duty / 0.18);
                col = mix(col, vec3<f32>(1.5), flash * 0.85);
            }
        }
    }

    col = aces_tonemap(col) * clamp(u.mix_ctrl.y, 0.0, 1.0) * edge_att;
    return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
