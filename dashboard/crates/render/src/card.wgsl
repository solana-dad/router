// The dense layers, drawn from values: a point is placed by the axes here,
// so that a chart that changes its scale sends the card nothing but them.

struct View {
    // The plot and the whole canvas, in the canvas' dots.
    corner: vec2f,
    size: vec2f,
    canvas: vec2f,
    // The axes: across, down.
    least: vec2f,
    most: vec2f,
    log: vec2f,
    // The width of a line, or of a dot, and how much it hides.
    width: f32,
    alpha: f32,
    // Cells: how many across and down, and the value of the strongest.
    cells: vec2f,
    top: f32,
    hue: vec4f,
    low: vec4f,
    high: vec4f,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<storage, read> points: array<vec2f>;
@group(0) @binding(1) var<storage, read> values: array<f32>;

// A value past it is a gap.
const GAP: f32 = 1e38;

struct Out {
    @builtin(position) at: vec4f,
    @location(0) across: vec2f,
}

fn part(v: f32, least: f32, most: f32, log_: f32) -> f32 {
    if (log_ > 0.0) {
        return log(max(v, least) / least) / log(most / least);
    }
    return (v - least) / (most - least);
}

fn place(p: vec2f) -> vec2f {
    let x = part(p.x, view.least.x, view.most.x, view.log.x);
    let y = part(p.y, view.least.y, view.most.y, view.log.y);
    return view.corner + vec2f(x, 1.0 - y) * view.size;
}

fn out(dot: vec2f, across: vec2f) -> Out {
    let part = dot / view.canvas;
    return Out(vec4f(part.x * 2.0 - 1.0, 1.0 - part.y * 2.0, 0.0, 1.0), across);
}

fn nowhere() -> Out {
    return Out(vec4f(2.0, 2.0, 0.0, 1.0), vec2f(0.0));
}

fn corner(v: u32) -> vec2f {
    return vec2f(f32(v & 1u), f32(v >> 1u));
}

fn paint(hue: vec4f, alpha: f32) -> vec4f {
    return vec4f(hue.rgb * alpha, alpha);
}

@vertex
fn line(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
    let a = points[i];
    let b = points[i + 1u];
    if (a.y > GAP || b.y > GAP) {
        return nowhere();
    }
    let start = place(a);
    let end = place(b);
    let long = length(end - start);
    let way = select(vec2f(1.0, 0.0), (end - start) / max(long, 1e-6), long > 1e-6);
    let c = corner(v);
    // Half a dot past each end, where the next one joins it, and half a dot
    // past each side, where it fades.
    let half = view.width * 0.5 + 0.5;
    let side = (c.y * 2.0 - 1.0) * half;
    let along = mix(start - way * 0.5, end + way * 0.5, c.x);
    return out(along + vec2f(-way.y, way.x) * side, vec2f(side, 0.0));
}

@fragment
fn stroke(in: Out) -> @location(0) vec4f {
    let edge = clamp(view.width * 0.5 + 0.5 - abs(in.across.x), 0.0, 1.0);
    return paint(view.hue, edge * view.alpha);
}

@vertex
fn area(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
    let a = points[i];
    let b = points[i + 1u];
    if (a.y > GAP || b.y > GAP) {
        return nowhere();
    }
    let c = corner(v);
    let on = select(a, b, c.x > 0.5);
    return out(place(vec2f(on.x, select(on.y, 0.0, c.y > 0.5))), vec2f(0.0));
}

@fragment
fn wash(in: Out) -> @location(0) vec4f {
    return paint(view.hue, 0.14);
}

fn spot(v: u32, p: vec2f) -> Out {
    if (p.y > GAP) {
        return nowhere();
    }
    let half = view.width * 0.5 + 0.5;
    let across = (corner(v) * 2.0 - 1.0) * half;
    return out(place(p) + across, across);
}

// A point between two gaps: no line shows it.
@vertex
fn alone(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
    let before = i > 0u && points[i - 1u].y <= GAP;
    let after = i + 1u < arrayLength(&points) && points[i + 1u].y <= GAP;
    if (before || after) {
        return nowhere();
    }
    return spot(v, points[i]);
}

@vertex
fn mote(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
    return spot(v, points[i]);
}

@fragment
fn disc(in: Out) -> @location(0) vec4f {
    let edge = clamp(view.width * 0.5 + 0.5 - length(in.across), 0.0, 1.0);
    return paint(view.hue, edge * view.alpha);
}

// The cells' own stretch is the plot of their view.
@vertex
fn sheet(@builtin(vertex_index) v: u32) -> Out {
    let c = corner(v);
    return out(view.corner + c * view.size, vec2f(c.x, 1.0 - c.y));
}

@fragment
fn cell(in: Out) -> @location(0) vec4f {
    // The strongest of the cells under this dot, where they are smaller.
    let half = 0.5 / view.size;
    let end = view.cells - 1.0;
    let first = vec2u(clamp((in.across - half) * view.cells + 0.5, vec2f(0.0), end));
    let past = vec2u(clamp((in.across + half) * view.cells + 0.5, vec2f(0.0), end + 1.0));
    let mid = vec2u(clamp(in.across * view.cells, vec2f(0.0), end));
    var value = values[mid.x * u32(view.cells.y) + mid.y];
    for (var x = first.x; x < min(past.x, first.x + 16u); x++) {
        for (var y = first.y; y < min(past.y, first.y + 16u); y++) {
            value = max(value, values[x * u32(view.cells.y) + y]);
        }
    }
    if (value <= 0.0) {
        discard;
    }
    // As `cells::shade`: the page's own colour, the hue, then its text's.
    let t = sqrt(clamp(value / view.top, 0.0, 1.0));
    let under = mix(view.low, view.hue, 0.2 + t / 0.65 * 0.8);
    let over = mix(view.hue, view.high, (t - 0.65) / 0.35 * 0.8);
    return paint(select(under, over, t > 0.65), 1.0);
}
