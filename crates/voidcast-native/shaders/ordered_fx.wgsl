// One spatial effect, then any number of point operations, in rack order.
// The entire pass samples the same previous surface. Spatial operations own
// the sampled alpha (including holes); colour effects leave it untouched.
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

fn fx_sample(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(layer_tex_0, layer_sampler, uv, 0.0);
}

fn fx_apply(px: vec4<f32>, uv: vec2<f32>, kind: u32, v: f32) -> vec4<f32> {
    let c = px.rgb;
    let beat = u.time_fft.y;
    let t = u.time_fft.x;
    let inv = u.resolution.zw;
    var rgb = c;
    switch kind {
        case 0u: { // Chroma
            rgb = mix(vec3<f32>(dot(c, LUMA)), c, v);
        }
        case 1u, 11u: { // RGB split / radial split
            let delta = select(vec2<f32>(v * inv.x, 0.0),
                               (uv - 0.5) * (2.0 * v * inv.y), kind == 11u);
            rgb = vec3<f32>(fx_sample(uv + delta).r, c.g, fx_sample(uv - delta).b);
        }
        case 2u: {
            let d = length(uv - 0.5) * 1.41421356;
            rgb *= 1.0 - smoothstep(v * 0.45, v * 1.15, d);
        }
        case 3u: { // Strobe: positive rates are beat locked, negative rates Hz
            let duty = fract(select(t, beat, v > 0.0) * abs(v));
            rgb = mix(c, vec3<f32>(1.5), max(0.0, 1.0 - duty / 0.18) * 0.85);
        }
        case 4u: { // Bloom
            let luma = max(dot(c, LUMA), 0.0);
            rgb += c * (smoothstep(0.20, 1.15, luma) * v * 1.10);
            rgb += mix(COL_STEEL, COL_ICE_BLUE, 0.5) * (pow(luma, 1.45) * v * 0.12);
        }
        case 5u: {
            let p = to_centered_aspect(uv);
            let a = atan2(p.y, select(p.x, 1e-6, abs(p.x) < 1e-6 && abs(p.y) < 1e-6));
            let sector = TAU / v;
            let angle = abs(fract((a + PI) / sector) * 2.0 - 1.0) * (sector * 0.5);
            return fx_sample(vec2<f32>(cos(angle) / aspect_vec(), sin(angle)) * length(p) + 0.5);
        }
        case 6u: {
            let axis = 1.0 - 0.5 * min(v, 1.0);
            var x = uv.x;
            if (v > 1.0) {
                let tiled = (x - 0.5) * v + 0.5;
                x = 1.0 - abs(2.0 * fract(tiled * 0.5) - 1.0);
            }
            return fx_sample(vec2<f32>(axis - abs(x - axis), uv.y));
        }
        case 7u: {
            let row = u32(uv.y * 72.0);
            let tick = u32(max(t, 0.0) * 14.0);
            let code = ((row * 15731u) ^ (tick * 789221u)) & 1023u;
            let noise = f32(code) / 511.5 - 1.0;
            var p = px;
            if (abs(noise) > 0.55) {
                p = fx_sample(vec2<f32>(fract(uv.x + noise * v * 0.14), uv.y));
            }
            let flash = 1.0 - fract(t * 7.0);
            return vec4<f32>(mix(p.rgb, p.brg, v * flash * flash * flash), p.a);
        }
        case 8u: {
            let phase = clamp(beat, 0.0, 1.0);
            let wave = sin(TAU * (length(to_centered_aspect(uv)) * 5.0 - phase * 2.0));
            let offset = wave * (1.0 - phase) * (1.0 - phase) * v * 0.28;
            return fx_sample(uv + (uv - 0.5) * offset);
        }
        case 9u: {
            let luma = max(dot(c, LUMA), 0.0);
            let phase = TAU * (floor(luma * 12.0) / 12.0 + t * 0.18);
            let palette = 0.6 + 0.5 * cos(phase + vec3<f32>(0.0, 2.094395, 4.18879));
            rgb = mix(c, palette * (1.5 * luma), v);
        }
        case 10u: {
            let dx = fx_sample(uv + vec2<f32>(inv.x, 0.0)).rgb - c;
            let dy = fx_sample(uv + vec2<f32>(0.0, inv.y)).rgb - c;
            let glow = smoothstep(0.025, 0.40, sqrt(dot(dx, dx) + dot(dy, dy))) * v;
            let tint = mix(COL_ICE_BLUE, COL_AMBER, 0.5 + 0.5 * sin(TAU * (uv.x + uv.y + beat)));
            rgb += tint * (glow * 1.8);
        }
        case 12u: {
            let cell = vec2<f32>(1.0 / aspect_vec(), 1.0) * (max(2.0, v) / 432.0);
            let grid = floor((uv - 0.5) / cell + 0.50001) * cell + 0.5;
            return fx_sample(mix(uv, clamp(grid, vec2<f32>(0.0), vec2<f32>(1.0)), min(1.0, v * 0.5)));
        }
        case 13u: {
            let steps = max(1.0, floor(exp2(7.0 * (1.0 - v)) * 2.0 - 0.5));
            rgb = floor(c * steps + 0.5) / steps;
        }
        case 14u: {
            let angle = TAU * v;
            let cosine = cos(angle);
            let gray = (c.r + c.g + c.b) * (1.0 - cosine) / 3.0;
            let rotated = c * cosine + gray + (c.brg - c.gbr) * (sin(angle) * 0.57735026);
            rgb = clamp(rotated, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 15u: { rgb = mix(c, 1.0 - c, v); }
        case 16u: {
            let slat = uv.y * 16.0 + 0.00001;
            let wave = cos(TAU * (beat - floor(slat) * 0.125 - uv.x * 0.22));
            let aperture = 0.53 + 0.39 * wave;
            let shade = smoothstep(aperture - 0.055, aperture + 0.055, fract(slat));
            rgb *= 1.0 - shade * 0.94 * v;
        }
        case 17u: {
            let luma = dot(c, LUMA);
            let ripple = 0.06 * sin(TAU * (uv.y * 2.0 + luma * 0.7))
                       + 0.014 * sin(TAU * (uv.y * 11.0 + uv.x * 2.0));
            let tide = cos(TAU * (uv.x * 0.78 + ripple - beat));
            let brush = luma + tide * 0.16 + ripple;
            let wash = smoothstep(0.09, 0.80, brush);
            let rim = 1.0 - smoothstep(0.0, 0.055, abs(brush - 0.53));
            let paper = mix(vec3<f32>(0.018, 0.055, 0.080), vec3<f32>(1.0, 0.955, 0.82), wash);
            let ink = mix(paper, vec3<f32>(0.69, 0.145, 0.065), rim * 0.78);
            rgb = mix(c, ink * smoothstep(0.0, 0.09, luma), v);
        }
        case 18u: {
            let tiled = (uv - 0.5) * (1.0 + 4.0 * v) + 0.5;
            return fx_sample(1.0 - abs(2.0 * fract(tiled * 0.5) - 1.0));
        }
        case 19u: {
            // Same map as cpu_fallback::rack::twist_uv. Work in physical
            // pixels so a portrait panel and a wide wall have the same core.
            let aspect = aspect_vec();
            let p = to_centered_aspect(uv);
            let short_side = min(1.0, aspect);
            let r2 = 4.0 * dot(p, p) / (short_side * short_side);
            if (r2 >= 1.0 || v <= 0.0) { return px; }
            // A stable hub with a delayed impulse through the outer rings.
            // Both polynomials join with matching velocity at the beat wrap.
            let b = fract(beat);
            let z = b * (1.0 - b);
            let pulse = 1.0 - 32.0 * z * z;
            let lag = 10.4 * z * (1.0 - 2.0 * b);
            let drive = v * (1.0 + v * (1.0 - v));
            let rim = 1.0 - r2;
            let q = drive * rim * rim * rim *
                (0.98 + 0.055 * pulse + r2 * (0.28 * pulse + 0.30 * lag));
            // Exact rotation through 4*atan(q), expressed as displacement.
            // No polar singularity, sqrt or trigonometry per pixel.
            let q2 = q * q;
            let den = 1.0 + q2;
            let delta = (vec2<f32>(-p.y, p.x) * (1.0 - q2) - p * (2.0 * q)) *
                (4.0 * q / (den * den));
            let at = uv + vec2<f32>(delta.x / aspect, delta.y);
            // High shear can collapse several input lines onto one pixel.
            // Feather two taps along the rotated tangent, only on that band.
            let spread = 6.0 * r2 * rim * rim * drive - 0.25;
            if (spread <= 0.0 || min(u.resolution.x, u.resolution.y) < 32.0) {
                return fx_sample(at);
            }
            let spun = p + delta;
            let step_px = vec2<f32>(-spun.y, spun.x) *
                ((4.0 - 2.0 * r2) * spread / short_side);
            let a = fx_sample(at + step_px * inv);
            let b_sample = fx_sample(at - step_px * inv);
            let coverage = a.a + b_sample.a;
            return vec4<f32>((a.rgb * a.a + b_sample.rgb * b_sample.a) /
                             max(coverage, 0.000001), coverage * 0.5);
        }
        case 20u: { return fx_sample((uv - 0.5) / (1.0 + v) + 0.5); }
        case 21u: { // Light sweep. Smooth wrap on both the wall and the beat.
            let skew = (uv.y - 0.5) * min(0.23 / aspect_vec(), 0.4);
            let d = fract(uv.x + skew - beat + 0.5) - 0.5;
            let core = 1.0 - smoothstep(0.0, 0.077, abs(d));
            let halo = 1.0 - smoothstep(0.045, 0.235, abs(d));
            let tint = mix(vec3<f32>(1.0, 0.64, 0.29), vec3<f32>(0.55, 0.82, 1.0),
                           smoothstep(-0.11, 0.11, d));
            let luma = max(dot(c, LUMA), 0.0);
            let light = (0.60 * core + 0.34 * halo) * luma / (0.16 + luma);
            rgb += tint * (light * v);
        }
        case 22u: { // Luma-preserving indigo / apricot duotone.
            let luma = max(dot(c, LUMA), 0.0);
            let tint = mix(vec3<f32>(0.32, -0.28, 1.8), vec3<f32>(0.97, -0.2, -0.88),
                           smoothstep(0.13, 0.78, luma));
            let chroma = luma * max(1.0 - luma, 0.0);
            rgb = mix(c, luma + (tint - dot(tint, LUMA)) * chroma, v);
        }
        case 23u: { // Lens. The rim has zero displacement and slope.
            let p = to_centered_aspect(uv);
            let radius = 0.5 * min(1.0, aspect_vec());
            let falloff = 1.0 - dot(p, p) / (radius * radius);
            if (falloff <= 0.0) { return px; }
            let scale = 1.0 - 0.5 * v * falloff * falloff;
            return fx_sample((uv - 0.5) * scale + 0.5);
        }
        case 24u: { // Scan lines: periodic with constant average transmission.
            let rows = min(floor(u.resolution.y / 8.0), 120.0);
            if (rows == 0.0) { return px; }
            let phase = fract(uv.y * rows) - beat;
            let frequency = rows * inv.y;
            // sinc(pi * frequency), error < 0.0002 below 1/8 cycle/pixel.
            let aperture = 1.0 - (PI * PI / 6.0) * frequency * frequency;
            let shade = 0.34 * (1.0 - aperture * cos(TAU * phase));
            rgb *= 1.0 - shade * v;
        }
        case 25u: { // Silver print. Fine, stationary grain; black and white stay pinned.
            let y = clamp(dot(c, LUMA), 0.0, 1.0);
            let cell = vec2<u32>(uv * u.resolution.xy);
            let seed = cell.x * 1973u + cell.y * 9277u + 891u;
            let code = (seed ^ (seed >> 8u)) * 2246822519u;
            let grain = f32(code >> 24u) / 255.0 - 0.5;
            let density = y + y * (1.0 - y) * (0.62 * y - 0.23 + 0.10 * grain);
            let tint = mix(vec3<f32>(-0.14, -0.025, 0.16), vec3<f32>(0.12, 0.03, -0.13),
                           smoothstep(0.18, 0.80, y));
            rgb = mix(c, density + tint * (density * (1.0 - density)), v);
        }
        case 26u: { // Heat map. A travelling contour, not a global flash.
            let y = clamp(dot(c, LUMA), 0.0, 1.0);
            let d = 2.0 * abs(fract(uv.x + 0.22 * uv.y - beat) - 0.5);
            let heat = y + 0.20 * y * (1.0 - y) * (2.0 * smoothstep(0.0, 1.0, d) - 1.0);
            let cold = vec3<f32>(0.16, 0.055, 0.60) * smoothstep(0.0, 0.18, heat);
            let flame = mix(cold, vec3<f32>(0.99, 0.16, 0.36), smoothstep(0.18, 0.46, heat));
            let ember = mix(flame, vec3<f32>(1.0, 0.70, 0.13), smoothstep(0.46, 0.75, heat));
            rgb = mix(c, mix(ember, vec3<f32>(1.0), smoothstep(0.75, 1.0, heat)), v);
        }
        case 27u: { // Halftone. Fixed screen angle and pitch as strength changes.
            let y = clamp(dot(c, LUMA), 0.0, 1.0);
            let pitch = max(7.0, min(u.resolution.x, u.resolution.y) / 72.0);
            let p = (uv - 0.5) * u.resolution.xy / pitch;
            let cell = fract(vec2<f32>(0.8 * p.x + 0.6 * p.y, -0.6 * p.x + 0.8 * p.y) + 0.5) - 0.5;
            let r2 = dot(cell, cell);
            // Exact disc area to the cell edge, cubic shoulder across its corners.
            let k = clamp(2.0 - 4.0 * r2, 0.0, 1.0);
            let area = select(PI * r2, 1.0 - (1.0 - 0.25 * PI) * k * k * k, r2 > 0.25);
            let aa = 1.32 / pitch;
            let cover = smoothstep(area - aa, area + aa, y);
            let paper = mix(vec3<f32>(0.012, 0.04, 0.08), vec3<f32>(1.0, 0.90, 0.69), cover);
            let print_color = mix(paper, vec3<f32>(1.0), smoothstep(0.88, 1.0, y));
            rgb = mix(c, print_color, v * smoothstep(0.0, 0.09, y));
        }
        case 28u: { rgb = aces_tonemap(c); }
        default: {}
    }
    return vec4<f32>(rgb, px.a);
}

fn apply_ordered_fx(in: VsOut) -> vec4<f32> {
    let uv = in.pos.xy * u.resolution.zw;
    var px = textureLoad(layer_tex_0, vec2<i32>(in.pos.xy), 0);
    let end = in.tag & 65535u;
    for (var i = in.tag >> 16u; i < end; i += 1u) {
        let op = u.ops[i];
        let wet = fx_apply(px, uv, u32(op.x), op.y);
        let mode = u32(op.w);
        let rgb = apply_blend(px.rgb, wet.rgb, op.z, mode);
        var a = op.z;
        if (mode == 5u) {
            a *= smoothstep(0.08, 0.30, dot(wet.rgb, LUMA));
        }
        // Keep intermediate HDR values finite even on long additive racks.
        px = vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(256.0)), mix(px.a, wet.a, a));
    }
    return px;
}

@fragment
fn fs_effect(in: VsOut) -> @location(0) vec4<f32> {
    return apply_ordered_fx(in);
}

// Unwarped master only. Preserve the half-float boundary of the original
// HDR target before applying the dimmer, just as fs_output does.
@fragment
fn fs_effect_output(in: VsOut) -> @location(0) vec4<f32> {
    let dimmer = clamp(u.mix_ctrl.y, 0.0, 1.0);
    if (u.flags.x != 0u || dimmer <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let rgb = quantizeToF16(apply_ordered_fx(in).rgb);
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * dimmer, 1.0);
}
