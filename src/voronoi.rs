//! Voronoi geometry and cell coloring.

use crate::config::Config;
use delaunator::{EMPTY, Point, next_halfedge, triangulate};
use rand_chacha::ChaCha8Rng;
use rand_chacha::rand_core::{Rng, SeedableRng};
use rayon::prelude::*;
use std::collections::{BinaryHeap, HashSet};

/// Marks a polygon edge that lies on the clipping rectangle.
const NO_NEIGHBOR: usize = usize::MAX;
/// Below this many points, clip against all of them instead of triangulating,
/// which fails for collinear points.
const MIN_TRIANGULATED: usize = 32;
/// Marks a cell without a color yet.
const UNSET: usize = usize::MAX;
/// Bounds the work when the palette is simply too small.
const MAX_REPAIRS: usize = 2000;
const MAX_SWAP_AREA: usize = 2000;

pub struct Diagram {
    /// Visible cell parts. A cell that wraps around has a piece on each side.
    pub pieces: Vec<Piece>,
    /// Palette index of each cell.
    pub colors: Vec<usize>,
}

pub struct Piece {
    pub cell: usize,
    pub polygon: Vec<Point>,
    /// Edges shared with another cell, each listed by only one of the two.
    pub borders: Vec<[Point; 2]>,
    neighbors: Vec<usize>,
}

/// Build the diagram, using `color_count` distinct colors.
pub fn generate(config: &Config, color_count: usize) -> Diagram {
    let size = [f64::from(config.width), f64::from(config.height)];
    let count = config.point_count();
    let mut rng = ChaCha8Rng::seed_from_u64(config.seed);
    let sites: Vec<Point> = (0..count)
        .map(|_| Point {
            x: unit(&mut rng) * size[0],
            y: unit(&mut rng) * size[1],
        })
        .collect();

    // Extend past the canvas so that borders just outside still show their
    // inner half. Wrapped copies only reach half a canvas away.
    let margin = |side: f64| (config.border_width / 2.0 + 1.0).min(side / 2.0);
    let (mx, my) = (margin(size[0]), margin(size[1]));

    // Surround the canvas with shifted copies along the wrapped axes, leaving
    // out those too far away to matter. `cells` maps each copy to its cell.
    let reach = largest_gap(&sites, size) + 2.0 * mx.max(my);
    let near = |v: f64, side: f64| v >= -reach && v <= side + reach;
    let shifts = |wrapped| {
        if wrapped {
            &[0.0, -1.0, 1.0][..]
        } else {
            &[0.0][..]
        }
    };
    let (mut points, mut cells) = (Vec::new(), Vec::new());
    for dy in shifts(config.wrap.y()) {
        for dx in shifts(config.wrap.x()) {
            for (cell, site) in sites.iter().enumerate() {
                let point = Point {
                    x: site.x + dx * size[0],
                    y: site.y + dy * size[1],
                };
                if near(point.x, size[0]) && near(point.y, size[1]) {
                    points.push(point);
                    cells.push(cell);
                }
            }
        }
    }
    let neighbors = delaunay_neighbors(&points);

    let rectangle = [
        Point { x: -mx, y: -my },
        Point {
            x: size[0] + mx,
            y: -my,
        },
        Point {
            x: size[0] + mx,
            y: size[1] + my,
        },
        Point {
            x: -mx,
            y: size[1] + my,
        },
    ];
    let mut pieces: Vec<Piece> = (0..points.len())
        .into_par_iter()
        .filter_map(|i| build_piece(i, &points, neighbors.as_deref(), &rectangle, &cells, size))
        .collect();
    // Draw in the same order on both sides of a seam.
    pieces.sort_by_key(|piece| piece.cell);

    let mut adjacency = vec![Vec::new(); count];
    for piece in &pieces {
        for &other in &piece.neighbors {
            adjacency[piece.cell].push(other);
            adjacency[other].push(piece.cell);
        }
    }
    adjacency.par_iter_mut().for_each(|list| {
        list.sort_unstable();
        list.dedup();
    });
    // A separate stream keeps the points independent of the coloring.
    let mut rng = ChaCha8Rng::seed_from_u64(config.seed);
    rng.set_stream(1);
    let colors = assign_colors(&adjacency, color_count, &mut rng);
    Diagram { pieces, colors }
}

/// Uniform in [0, 1).
fn unit(rng: &mut ChaCha8Rng) -> f64 {
    (rng.next_u64() >> 11) as f64 / (1u64 << 53) as f64
}

/// An upper bound on the distance from any canvas position to its closest site.
fn largest_gap(sites: &[Point], size: [f64; 2]) -> f64 {
    // If every box of a grid holds a site, no gap exceeds a box diagonal. About
    // 25 sites per box make an empty one, and thus the fallback, very unlikely.
    let box_side = (size[0] * size[1] * 25.0 / sites.len() as f64).sqrt();
    let boxes = size.map(|side| (side / box_side).ceil() as usize);
    let index =
        |v: f64, axis: usize| ((v / size[axis] * boxes[axis] as f64) as usize).min(boxes[axis] - 1);
    let mut filled = vec![false; boxes[0] * boxes[1]];
    for site in sites {
        filled[index(site.y, 1) * boxes[0] + index(site.x, 0)] = true;
    }
    if filled.contains(&false) {
        return f64::INFINITY;
    }
    (size[0] / boxes[0] as f64).hypot(size[1] / boxes[1] as f64)
}

/// Delaunay neighbors of each point, or `None` if there are too few points.
fn delaunay_neighbors(points: &[Point]) -> Option<Vec<Vec<usize>>> {
    if points.len() < MIN_TRIANGULATED {
        return None;
    }
    let mesh = triangulate(points);
    let mut neighbors = vec![Vec::new(); points.len()];
    for (edge, &a) in mesh.triangles.iter().enumerate() {
        let b = mesh.triangles[next_halfedge(edge)];
        neighbors[a].push(b);
        // Inner edges are visited once from each side, hull edges only once.
        if mesh.halfedges[edge] == EMPTY {
            neighbors[b].push(a);
        }
    }
    Some(neighbors)
}

/// Clip the rectangle to the area closest to point `i`.
fn build_piece(
    i: usize,
    points: &[Point],
    neighbors: Option<&[Vec<usize>]>,
    rectangle: &[Point; 4],
    cells: &[usize],
    size: [f64; 2],
) -> Option<Piece> {
    // Each vertex carries the neighbor across the edge that starts there.
    let mut polygon: Vec<(Point, usize)> =
        rectangle.iter().map(|p| (p.clone(), NO_NEIGHBOR)).collect();
    match neighbors {
        Some(neighbors) => {
            // The triangulation drops duplicate points; they own no area.
            if neighbors[i].is_empty() {
                return None;
            }
            for &j in &neighbors[i] {
                polygon = clip(&polygon, &points[i], &points[j], j);
            }
        }
        None => {
            for j in (0..points.len()).filter(|&j| j != i) {
                polygon = clip(&polygon, &points[i], &points[j], j);
            }
        }
    }
    if polygon.len() < 3 {
        return None;
    }

    let cell = cells[i];
    let mut borders = Vec::new();
    let mut adjacent = Vec::new();
    for (k, (start, j)) in polygon.iter().enumerate() {
        if *j == NO_NEIGHBOR {
            continue;
        }
        let end = &polygon[(k + 1) % polygon.len()].0;
        if i < *j {
            borders.push([start.clone(), end.clone()]);
        }
        // Only visible contact counts, so border width never affects colors.
        if cells[*j] != cell && length_inside(start, end, size) > 1e-6 {
            adjacent.push(cells[*j]);
        }
    }
    let polygon = polygon.into_iter().map(|(point, _)| point).collect();
    Some(Piece {
        cell,
        polygon,
        borders,
        neighbors: adjacent,
    })
}

/// Keep the part of a convex polygon that is closer to `site` than to `other`.
fn clip(
    polygon: &[(Point, usize)],
    site: &Point,
    other: &Point,
    other_index: usize,
) -> Vec<(Point, usize)> {
    let (nx, ny) = (other.x - site.x, other.y - site.y);
    let (cx, cy) = ((other.x + site.x) / 2.0, (other.y + site.y) / 2.0);
    let distance = |p: &Point| (p.x - cx) * nx + (p.y - cy) * ny;
    let mut result = Vec::with_capacity(polygon.len() + 1);
    for (k, (p, tag)) in polygon.iter().enumerate() {
        let q = &polygon[(k + 1) % polygon.len()].0;
        let (dp, dq) = (distance(p), distance(q));
        if dp <= 0.0 {
            result.push((p.clone(), *tag));
        }
        if (dp <= 0.0) != (dq <= 0.0) {
            let t = dp / (dp - dq);
            let crossing = Point {
                x: p.x + (q.x - p.x) * t,
                y: p.y + (q.y - p.y) * t,
            };
            result.push((crossing, if dp <= 0.0 { other_index } else { *tag }));
        }
    }
    result
}

/// Length of the part of segment `a`-`b` that lies on the canvas.
fn length_inside(a: &Point, b: &Point, size: [f64; 2]) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (start, delta, max) in [(a.x, dx, size[0]), (a.y, dy, size[1])] {
        if delta == 0.0 {
            if start < 0.0 || start > max {
                return 0.0;
            }
        } else {
            let (u, v) = (-start / delta, (max - start) / delta);
            t0 = t0.max(u.min(v));
            t1 = t1.min(u.max(v));
        }
    }
    (t1 - t0).max(0.0) * dx.hypot(dy)
}

/// Color the most constrained cell first, picking a random color that no
/// neighbor uses. If there is none, try to free one by recoloring nearby cells,
/// else pick the one fewest neighbors use.
fn assign_colors(adjacency: &[Vec<usize>], color_count: usize, rng: &mut ChaCha8Rng) -> Vec<usize> {
    let mut colors = vec![UNSET; adjacency.len()];
    let used_around = |cell: usize, colors: &[usize]| {
        let mut used: Vec<usize> = adjacency[cell]
            .iter()
            .map(|&n| colors[n])
            .filter(|&c| c != UNSET)
            .collect();
        used.sort_unstable();
        used.dedup();
        used.len()
    };
    let mut queue: BinaryHeap<(usize, usize, usize)> = adjacency
        .iter()
        .enumerate()
        .map(|(cell, list)| (0, list.len(), cell))
        .collect();
    let mut uses = vec![0; color_count];
    while let Some((_, _, cell)) = queue.pop() {
        if colors[cell] != UNSET {
            continue;
        }
        choose_color(cell, adjacency, &mut colors, &mut uses, rng);
        for &neighbor in &adjacency[cell] {
            if colors[neighbor] == UNSET {
                let used = used_around(neighbor, &colors);
                queue.push((used, adjacency[neighbor].len(), neighbor));
            }
        }
    }

    // Repair the few remaining clashes: recoloring a cell either resolves its
    // clash or moves it to a neighbor, where resolving it may be possible.
    let clashes = |cell: usize, colors: &[usize]| -> Vec<usize> {
        adjacency[cell]
            .iter()
            .copied()
            .filter(|&n| colors[n] == colors[cell])
            .collect()
    };
    let mut todo: Vec<usize> = (0..colors.len())
        .filter(|&cell| !clashes(cell, &colors).is_empty())
        .collect();
    for _ in 0..MAX_REPAIRS {
        let Some(cell) = todo.pop() else { break };
        if !clashes(cell, &colors).is_empty() {
            // Shuffle the surroundings, or the same clash could move in circles.
            let neighbor = adjacency[cell][(unit(rng) * adjacency[cell].len() as f64) as usize];
            let to = (unit(rng) * color_count as f64) as usize;
            if to != colors[neighbor] {
                swap_colors(vec![neighbor], &[], to, adjacency, &mut colors);
            }
            choose_color(cell, adjacency, &mut colors, &mut uses, rng);
            todo.extend(clashes(cell, &colors));
        }
    }
    colors
}

/// Set the color of one cell, given the colors around it.
fn choose_color(
    cell: usize,
    adjacency: &[Vec<usize>],
    colors: &mut [usize],
    uses: &mut [usize],
    rng: &mut ChaCha8Rng,
) {
    colors[cell] = UNSET;
    uses.fill(0);
    for &neighbor in &adjacency[cell] {
        if colors[neighbor] != UNSET {
            uses[colors[neighbor]] += 1;
        }
    }
    let fewest = *uses.iter().min().unwrap();
    let freed = if fewest > 0 {
        free_color(cell, adjacency, colors, uses.len())
    } else {
        None
    };
    colors[cell] = freed.unwrap_or_else(|| {
        let choices: Vec<usize> = (0..uses.len()).filter(|&c| uses[c] == fewest).collect();
        choices[(unit(rng) * choices.len() as f64) as usize]
    });
}

/// Free a color for `cell` by swapping two colors in the connected areas that
/// use them (Kempe chains), which keeps all other neighbors different.
fn free_color(
    cell: usize,
    adjacency: &[Vec<usize>],
    colors: &mut [usize],
    color_count: usize,
) -> Option<usize> {
    for from in 0..color_count {
        for to in (0..color_count).filter(|&to| to != from) {
            let around = |color: usize, colors: &[usize]| -> Vec<usize> {
                adjacency[cell]
                    .iter()
                    .copied()
                    .filter(|&n| colors[n] == color)
                    .collect()
            };
            let start = around(from, colors);
            let blocked = around(to, colors);
            if swap_colors(start, &blocked, to, adjacency, colors) {
                return Some(from);
            }
        }
    }
    None
}

/// Swap the color of `area` with `to`, spreading through all connected cells of
/// both colors. Changes nothing if that reaches a blocked cell or gets too big.
fn swap_colors(
    mut area: Vec<usize>,
    blocked: &[usize],
    to: usize,
    adjacency: &[Vec<usize>],
    colors: &mut [usize],
) -> bool {
    let from = colors[area[0]];
    let mut seen: HashSet<usize> = area.iter().copied().collect();
    let mut next = 0;
    while next < area.len() {
        for &n in &adjacency[area[next]] {
            if (colors[n] == from || colors[n] == to) && seen.insert(n) {
                if blocked.contains(&n) {
                    return false;
                }
                area.push(n);
            }
        }
        if area.len() > MAX_SWAP_AREA {
            return false;
        }
        next += 1;
    }
    for n in area {
        colors[n] = if colors[n] == from { to } else { from };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Wrap;

    const WRAPS: [Wrap; 4] = [Wrap::None, Wrap::Vertical, Wrap::Horizontal, Wrap::Torus];

    fn config(points: usize, wrap: Wrap, seed: u64) -> Config {
        let area = 400.0 * 300.0 / 1e6;
        let density = points as f64 / area;
        Config {
            density,
            width: 400,
            height: 300,
            wrap,
            seed,
            ..Config::default()
        }
    }

    fn area(polygon: &[Point]) -> f64 {
        let next = polygon.iter().cycle().skip(1);
        polygon
            .iter()
            .zip(next)
            .map(|(a, b)| a.x * b.y - b.x * a.y)
            .sum::<f64>()
            / 2.0
    }

    fn cell_at(diagram: &Diagram, x: f64, y: f64) -> usize {
        let contains = |polygon: &[Point]| {
            let next = polygon.iter().cycle().skip(1);
            polygon
                .iter()
                .zip(next)
                .all(|(a, b)| (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x) >= -1e-6)
        };
        diagram
            .pieces
            .iter()
            .find(|p| contains(&p.polygon))
            .unwrap()
            .cell
    }

    #[test]
    fn pieces_cover_the_canvas_once() {
        for wrap in WRAPS {
            for points in [1, 2, 3, 10, 40, 1000] {
                for seed in 0..20 {
                    let config = config(points, wrap, seed);
                    assert_eq!(config.point_count(), points);
                    let diagram = generate(&config, 6);
                    let total: f64 = diagram.pieces.iter().map(|p| area(&p.polygon)).sum();
                    // The default 2 px border adds a 2 px margin all around.
                    assert!(
                        (total - 404.0 * 304.0).abs() < 1e-3,
                        "{wrap:?} {points} {total}"
                    );
                }
            }
        }
    }

    #[test]
    fn wrapped_edges_match() {
        for wrap in WRAPS {
            for points in [1, 2, 10, 500] {
                let diagram = generate(&config(points, wrap, 3), 6);
                // Odd offsets avoid sampling exactly on a cell corner.
                let same_x = (0..60).all(|k| {
                    let y = k as f64 * 5.0 + 0.123;
                    cell_at(&diagram, 0.0, y) == cell_at(&diagram, 400.0, y)
                });
                let same_y = (0..80).all(|k| {
                    let x = k as f64 * 5.0 + 0.123;
                    cell_at(&diagram, x, 0.0) == cell_at(&diagram, x, 300.0)
                });
                assert!(same_x || !wrap.x(), "{wrap:?} {points}");
                assert!(same_y || !wrap.y(), "{wrap:?} {points}");
                if points == 500 {
                    assert_eq!((same_x, same_y), (wrap.x(), wrap.y()));
                }
            }
        }
    }

    fn conflicts(diagram: &Diagram) -> usize {
        let clash = |p: &Piece| {
            let own = diagram.colors[p.cell];
            p.neighbors
                .iter()
                .filter(|&&n| diagram.colors[n] == own)
                .count()
        };
        diagram.pieces.iter().map(clash).sum()
    }

    #[test]
    fn neighbors_differ() {
        for wrap in WRAPS {
            for seed in 0..20 {
                for colors in [6, 5, 4] {
                    let found = conflicts(&generate(&config(2000, wrap, seed), colors));
                    assert_eq!(found, 0, "{wrap:?} seed {seed}, {colors} colors");
                }
                // Too few colors must still work.
                generate(&config(200, wrap, seed), 1);
            }
        }
    }

    #[test]
    fn border_width_keeps_colors() {
        for wrap in WRAPS {
            let thin = Config {
                border_width: 0.0,
                ..config(300, wrap, 5)
            };
            let thick = Config {
                border_width: 60.0,
                ..thin.clone()
            };
            assert_eq!(generate(&thin, 5).colors, generate(&thick, 5).colors);
        }
    }
}
