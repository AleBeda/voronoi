//! Voronoi geometry and cell coloring.

use crate::config::{ColorBy, Config, PointId, Position, Wrap};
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
    /// The same cells with rounded corners, if there is a corner radius.
    pub pebbles: Vec<Pebble>,
    /// Color of each cell as a position in the palette. Fractions lie between a
    /// color and the next, where the first color follows the last.
    pub colors: Vec<f64>,
    /// The points before any edits by hand; see `edit_points`.
    pub unedited_points: Vec<Point>,
}

/// The visible part of a rounded cell: a polygon with an outline of the cell's
/// color, whose round joins make the corners.
pub struct Pebble {
    pub cell: usize,
    pub polygon: Vec<Point>,
    pub radius: f64,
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
    let random_sites = random_sites(config);
    let unedited_points = relax(random_sites.clone(), size, config.wrap, config.evenness);
    let (ids, sites): (Vec<PointId>, Vec<Point>) =
        edit_points(config, &unedited_points).into_iter().unzip();
    let count = sites.len();

    // Extend past the canvas so that borders just outside still show their
    // inner half. Wrapped copies only reach half a canvas away.
    let margin = size.map(|side| (config.border_width / 2.0 + 1.0).min(side / 2.0));
    let visible_pieces = |sites: &[Point]| -> Vec<Piece> {
        let tiling = Tiling::new(sites, size, config.wrap, margin);
        (0..tiling.points.len())
            .into_par_iter()
            .filter_map(|i| tiling.piece(i))
            .collect()
    };
    let mut pieces = visible_pieces(&sites);
    // Draw in the same order on both sides of a seam.
    pieces.sort_by_key(|piece| piece.cell);

    let colors = match config.color_by {
        ColorBy::Random => {
            // Start from the colors without relaxation or edits, so that cells
            // keep them, except where that makes neighbors equal.
            let neighbors = |sites: &[Point]| adjacency(&visible_pieces(sites), sites.len());
            let edited_neighbors = adjacency(&pieces, count);
            let edited = config.has_point_edits();
            let unedited = edited.then(|| neighbors(&unedited_points));
            let unedited_neighbors = unedited.as_ref().unwrap_or(&edited_neighbors);
            let mut colors = if config.evenness > 0.0 {
                let mut colors = random_colors(&neighbors(&random_sites), color_count, config.seed);
                separate_colors(unedited_neighbors, &mut colors, color_count, config.seed);
                colors
            } else {
                random_colors(unedited_neighbors, color_count, config.seed)
            };
            if edited {
                let color = |id: &PointId| match *id {
                    PointId::Random(i) => colors[i],
                    PointId::Added(i) => i % color_count,
                };
                colors = ids.iter().map(color).collect();
                separate_colors(&edited_neighbors, &mut colors, color_count, config.seed);
            }
            colors.into_iter().map(|color| color as f64).collect()
        }
        ColorBy::LeftRight => {
            let positions = sites.iter().map(|p| p.x / size[0]);
            gradient(positions, color_count, config.wrap.x())
        }
        ColorBy::TopBottom => {
            let positions = sites.iter().map(|p| p.y / size[1]);
            gradient(positions, color_count, config.wrap.y())
        }
        ColorBy::Size => {
            let cells = whole_cells(&sites, size, config.wrap, 0.0);
            let areas: Vec<f64> = cells.iter().map(|polygon| area(polygon)).collect();
            // Ranks use the whole palette evenly, whatever the range of sizes.
            let mut order: Vec<usize> = (0..count).collect();
            order.sort_by(|&a, &b| areas[a].total_cmp(&areas[b]));
            let mut ranks = vec![0.0; count];
            for (rank, cell) in order.into_iter().enumerate() {
                ranks[cell] = rank as f64 / (count - 1).max(1) as f64;
            }
            gradient(ranks.into_iter(), color_count, false)
        }
    };
    let pebbles = if config.corner_radius > 0.0 {
        pebbles(&sites, size, config)
    } else {
        Vec::new()
    };
    Diagram {
        pieces,
        pebbles,
        colors,
        unedited_points,
    }
}

/// Apply the edits by hand to the other points. Edits that do not fit the image,
/// such as positions outside a smaller canvas, have no effect.
///
/// Edited points come last, because later cells give way when colors clash.
pub fn edit_points(config: &Config, unedited: &[Point]) -> Vec<(PointId, Point)> {
    let on_canvas = |p: Position| {
        let inside = (0.0..=f64::from(config.width)).contains(&p.x)
            && (0.0..=f64::from(config.height)).contains(&p.y);
        inside.then_some(Point { x: p.x, y: p.y })
    };
    let mut kept: Vec<Option<Point>> = unedited.iter().cloned().map(Some).collect();
    for &index in &config.delete_points {
        if let Some(point) = kept.get_mut(index) {
            *point = None;
        }
    }
    let mut edited = Vec::new();
    // If a point is moved twice, the last move counts.
    for movement in config.move_points.iter().rev() {
        if let (Some(to), Some(point)) = (on_canvas(movement.to), kept.get_mut(movement.index))
            && point.take().is_some()
        {
            edited.push((PointId::Random(movement.index), to));
        }
    }
    edited.reverse();
    for (i, &position) in config.add_points.iter().enumerate() {
        edited.extend(on_canvas(position).map(|point| (PointId::Added(i), point)));
    }
    let mut points: Vec<(PointId, Point)> = kept
        .into_iter()
        .enumerate()
        .filter_map(|(i, point)| Some((PointId::Random(i), point?)))
        .chain(edited)
        .collect();
    // An image needs at least one point.
    if points.is_empty() {
        points.push((PointId::Random(0), unedited[0].clone()));
    }
    points
}

/// The random points that the cells belong to.
fn random_sites(config: &Config) -> Vec<Point> {
    let mut rng = ChaCha8Rng::seed_from_u64(config.seed);
    (0..config.point_count())
        .map(|_| Point {
            x: unit(&mut rng) * f64::from(config.width),
            y: unit(&mut rng) * f64::from(config.height),
        })
        .collect()
}

/// Even out the cells by repeatedly moving each point to the center of its cell
/// (Lloyd's algorithm). The last move can be partial, so the result changes
/// smoothly with `evenness`.
fn relax(mut sites: Vec<Point>, size: [f64; 2], wrap: Wrap, evenness: f64) -> Vec<Point> {
    // The effect of each move shrinks, so higher settings need many more.
    let mut moves = evenness * evenness / 2.0;
    while moves > 0.0 {
        let cells = whole_cells(&sites, size, wrap, 0.0);
        let part = moves.min(1.0);
        sites.par_iter_mut().zip(cells).for_each(|(site, polygon)| {
            let Some(center) = center(&polygon) else {
                return;
            };
            site.x += (center.x - site.x) * part;
            site.y += (center.y - site.y) * part;
            if wrap.x() {
                site.x = site.x.rem_euclid(size[0]);
            }
            if wrap.y() {
                site.y = site.y.rem_euclid(size[1]);
            }
        });
        moves -= 1.0;
    }
    sites
}

/// The center of mass, or `None` if the polygon has no area.
fn center(polygon: &[Point]) -> Option<Point> {
    let area = area(polygon);
    if area <= 0.0 {
        return None;
    }
    // Relative to a corner, which avoids losing precision to large coordinates.
    let origin = polygon.first()?;
    let (mut x, mut y) = (0.0, 0.0);
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let (ax, ay) = (a.x - origin.x, a.y - origin.y);
        let (bx, by) = (b.x - origin.x, b.y - origin.y);
        let cross = ax * by - bx * ay;
        x += (ax + bx) * cross;
        y += (ay + by) * cross;
    }
    Some(Point {
        x: origin.x + x / (6.0 * area),
        y: origin.y + y / (6.0 * area),
    })
}

/// Spread positions from 0 to 1 over the palette. A cyclic gradient returns to
/// the first color at the end, so that it continues across a seam.
fn gradient(positions: impl Iterator<Item = f64>, color_count: usize, cyclic: bool) -> Vec<f64> {
    let steps = if cyclic { color_count } else { color_count - 1 };
    positions.map(|p| p * steps as f64).collect()
}

/// The visible neighbors of each cell.
fn adjacency(pieces: &[Piece], count: usize) -> Vec<Vec<usize>> {
    let mut adjacency = vec![Vec::new(); count];
    for piece in pieces {
        for &other in &piece.neighbors {
            adjacency[piece.cell].push(other);
            adjacency[other].push(piece.cell);
        }
    }
    adjacency.par_iter_mut().for_each(|list| {
        list.sort_unstable();
        list.dedup();
    });
    adjacency
}

/// Random colors that differ between neighbors where possible.
fn random_colors(adjacency: &[Vec<usize>], color_count: usize, seed: u64) -> Vec<usize> {
    // A separate stream keeps the points independent of the coloring.
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    rng.set_stream(1);
    assign_colors(adjacency, color_count, &mut rng)
}

/// Change as few colors as possible to make neighbors differ.
fn separate_colors(adjacency: &[Vec<usize>], colors: &mut [usize], color_count: usize, seed: u64) {
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    rng.set_stream(2);
    for cell in 0..colors.len() {
        // Each cell has its own preference, independent of what others do, so
        // that similar diagrams get similar colors.
        let preferred = (unit(&mut rng) * color_count as f64) as usize;
        if adjacency[cell]
            .iter()
            .any(|&n| n < cell && colors[n] == colors[cell])
        {
            let order = || (0..color_count).map(|i| (preferred + i) % color_count);
            let is_free = |cell: usize, color: usize, colors: &[usize]| {
                adjacency[cell].iter().all(|&n| colors[n] != color)
            };
            if let Some(color) = order().find(|&color| is_free(cell, color, colors)) {
                colors[cell] = color;
                continue;
            }
            // Take the color of a neighbor that can switch to another one.
            let trade = order().find_map(|color| {
                let mut users = adjacency[cell].iter().filter(|&&n| colors[n] == color);
                let (Some(&user), None) = (users.next(), users.next()) else {
                    return None;
                };
                let other = order().find(|&c| c != color && is_free(user, c, colors))?;
                Some((color, user, other))
            });
            if let Some((color, user, other)) = trade {
                colors[user] = other;
                colors[cell] = color;
            }
        }
    }
    // Rarely needed, because it can change many more cells.
    repair_colors(adjacency, colors, color_count, &mut rng);
}

/// The complete polygon of each cell, even where it crosses a wrapped edge.
/// Along the other axes, cells end `outside` pixels beyond the canvas.
fn whole_cells(sites: &[Point], size: [f64; 2], wrap: Wrap, outside: f64) -> Vec<Vec<Point>> {
    let gap = largest_gap(sites, size);
    let margin = |side: f64, wrapped| {
        if wrapped {
            gap.min(side / 2.0)
        } else {
            outside
        }
    };
    let margin = [margin(size[0], wrap.x()), margin(size[1], wrap.y())];
    let tiling = Tiling::new(sites, size, wrap, margin);
    // The first points are the sites themselves, before their copies.
    (0..sites.len())
        .into_par_iter()
        .map(|i| tiling.piece(i).map_or(Vec::new(), |piece| piece.polygon))
        .collect()
}

/// Round all cells, leaving room for the border between them.
fn pebbles(sites: &[Point], size: [f64; 2], config: &Config) -> Vec<Pebble> {
    // Round whole cells, not just their visible parts, so that both sides of a
    // seam match. At other edges, cells end where their corners are hidden, but
    // no further out than about half a cell, or large radii would leave holes.
    let half_cell = (size[0] * size[1] / sites.len() as f64).sqrt() / 2.0;
    let outside = config.border_width / 2.0 + config.corner_radius.min(half_cell);
    let cells = whole_cells(sites, size, config.wrap, outside);
    let shifts = shifts(size, config.wrap);
    let round = |(cell, polygon): (usize, &Vec<Point>)| {
        let (polygon, radius) =
            round_corners(polygon, config.border_width / 2.0, config.corner_radius)?;
        let copies = shifts.iter().map(|[dx, dy]| -> Vec<Point> {
            let shifted = polygon.iter().map(|p| Point {
                x: p.x + dx,
                y: p.y + dy,
            });
            shifted.collect()
        });
        let visible = copies.filter(|polygon| {
            let inside = |values: &mut dyn Iterator<Item = f64>, side: f64| {
                let (min, max) = values.fold((f64::MAX, f64::MIN), |(min, max), v| {
                    (min.min(v), max.max(v))
                });
                max + radius >= 0.0 && min - radius <= side
            };
            inside(&mut polygon.iter().map(|p| p.x), size[0])
                && inside(&mut polygon.iter().map(|p| p.y), size[1])
        });
        let pebbles: Vec<Pebble> = visible
            .map(|polygon| Pebble {
                cell,
                polygon,
                radius,
            })
            .collect();
        Some(pebbles)
    };
    let pebbles: Vec<_> = cells.par_iter().enumerate().filter_map(round).collect();
    pebbles.into_iter().flatten().collect()
}

/// Shrink a cell by `gap` and round its corners. Returns the polygon that gives
/// this shape once it is outlined with the returned radius, or `None` if
/// nothing is left. Cells too small for the radius get a smaller one.
fn round_corners(cell: &[Point], gap: f64, radius: f64) -> Option<(Vec<Point>, f64)> {
    let fits = |radius: f64| {
        let polygon = shrink(cell, gap + radius);
        (area(&polygon) > 1e-9).then_some((polygon, radius))
    };
    fits(radius).or_else(|| {
        let (mut low, mut high) = (0.0, radius);
        for _ in 0..30 {
            let middle = (low + high) / 2.0;
            if fits(middle).is_some() {
                low = middle;
            } else {
                high = middle;
            }
        }
        // Stay clear of the limit, where the polygon collapses to a point.
        fits(low * 0.98)
    })
}

/// Move all edges of a convex polygon inwards.
fn shrink(polygon: &[Point], distance: f64) -> Vec<Point> {
    let mut result: Vec<(Point, usize)> =
        polygon.iter().map(|p| (p.clone(), NO_NEIGHBOR)).collect();
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let length = (b.x - a.x).hypot(b.y - a.y);
        if length > 0.0 {
            // Clip at the shifted edge, halfway between these two points.
            let (nx, ny) = (-(b.y - a.y) / length, (b.x - a.x) / length);
            let at = |d: f64| Point {
                x: a.x + nx * d,
                y: a.y + ny * d,
            };
            let (inner, outer) = (at(distance + 1.0), at(distance - 1.0));
            result = clip(&result, &inner, &outer, NO_NEIGHBOR);
        }
    }
    result.into_iter().map(|(point, _)| point).collect()
}

fn area(polygon: &[Point]) -> f64 {
    let next = polygon.iter().cycle().skip(1);
    let twice: f64 = polygon
        .iter()
        .zip(next)
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum();
    twice / 2.0
}

/// The canvas and its surroundings, including copies along the wrapped axes.
struct Tiling {
    size: [f64; 2],
    points: Vec<Point>,
    /// The cell that each point belongs to.
    cells: Vec<usize>,
    /// Delaunay neighbors, or `None` if there are too few points.
    neighbors: Option<Vec<Vec<usize>>>,
    /// Cells are cut off at this rectangle.
    rectangle: [Point; 4],
}

impl Tiling {
    /// Prepare cells that are exact up to `margin` pixels outside the canvas.
    fn new(sites: &[Point], size: [f64; 2], wrap: Wrap, margin: [f64; 2]) -> Tiling {
        // Leave out copies that are too far away to matter.
        let [mx, my] = margin;
        let reach = largest_gap(sites, size) + 2.0 * mx.max(my);
        let near = |v: f64, side: f64| v >= -reach && v <= side + reach;
        let (mut points, mut cells) = (Vec::new(), Vec::new());
        for [dx, dy] in shifts(size, wrap) {
            for (cell, site) in sites.iter().enumerate() {
                let point = Point {
                    x: site.x + dx,
                    y: site.y + dy,
                };
                if near(point.x, size[0]) && near(point.y, size[1]) {
                    points.push(point);
                    cells.push(cell);
                }
            }
        }
        let neighbors = delaunay_neighbors(&points);
        let (right, bottom) = (size[0] + mx, size[1] + my);
        let rectangle =
            [(-mx, -my), (right, -my), (right, bottom), (-mx, bottom)].map(|(x, y)| Point { x, y });
        Tiling {
            size,
            points,
            cells,
            neighbors,
            rectangle,
        }
    }

    /// Clip the rectangle to the area closest to point `i`.
    fn piece(&self, i: usize) -> Option<Piece> {
        let Tiling { points, cells, .. } = self;
        // Each vertex carries the neighbor across the edge that starts there.
        let mut polygon: Vec<(Point, usize)> = self
            .rectangle
            .iter()
            .map(|p| (p.clone(), NO_NEIGHBOR))
            .collect();
        match &self.neighbors {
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
            if cells[*j] != cell && length_inside(start, end, self.size) > 1e-6 {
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
}

/// Offsets of the canvas itself, then of its copies along the wrapped axes.
fn shifts(size: [f64; 2], wrap: Wrap) -> Vec<[f64; 2]> {
    let along = |wrapped, side: f64| {
        if wrapped {
            vec![0.0, -side, side]
        } else {
            vec![0.0]
        }
    };
    let mut shifts = Vec::new();
    for dy in along(wrap.y(), size[1]) {
        for dx in along(wrap.x(), size[0]) {
            shifts.push([dx, dy]);
        }
    }
    shifts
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
    repair_colors(adjacency, &mut colors, color_count, rng);
    colors
}

/// Repair the few remaining clashes: recoloring a cell either resolves its clash
/// or moves it to a neighbor, where resolving it may be possible.
fn repair_colors(
    adjacency: &[Vec<usize>],
    colors: &mut [usize],
    color_count: usize,
    rng: &mut ChaCha8Rng,
) {
    let mut uses = vec![0; color_count];
    let clashes = |cell: usize, colors: &[usize]| -> Vec<usize> {
        adjacency[cell]
            .iter()
            .copied()
            .filter(|&n| colors[n] == colors[cell])
            .collect()
    };
    let mut todo: Vec<usize> = (0..colors.len())
        .filter(|&cell| !clashes(cell, colors).is_empty())
        .collect();
    for _ in 0..MAX_REPAIRS {
        let Some(cell) = todo.pop() else { break };
        if !clashes(cell, colors).is_empty() {
            // Shuffle the surroundings, or the same clash could move in circles.
            let neighbor = adjacency[cell][(unit(rng) * adjacency[cell].len() as f64) as usize];
            let to = (unit(rng) * color_count as f64) as usize;
            if to != colors[neighbor] {
                swap_colors(vec![neighbor], &[], to, adjacency, colors);
            }
            choose_color(cell, adjacency, colors, &mut uses, rng);
            todo.extend(clashes(cell, colors));
        }
    }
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
    fn whole_cells_fill_the_canvas() {
        for wrap in WRAPS {
            for points in [1, 2, 3, 10, 40, 1000] {
                for seed in 0..10 {
                    let config = config(points, wrap, seed);
                    let cells = whole_cells(&random_sites(&config), [400.0, 300.0], wrap, 0.0);
                    assert_eq!(cells.len(), points);
                    let total: f64 = cells.iter().map(|polygon| area(polygon)).sum();
                    assert!(
                        (total - 400.0 * 300.0).abs() < 1e-3,
                        "{wrap:?} {points} {total}"
                    );
                }
            }
        }
    }

    #[test]
    fn gradients_follow_the_cells() {
        let with = |color_by, wrap| Config {
            color_by,
            ..config(300, wrap, 4)
        };
        let sites = random_sites(&with(ColorBy::Random, Wrap::None));
        let flat = generate(&with(ColorBy::LeftRight, Wrap::None), 5).colors;
        let round = generate(&with(ColorBy::LeftRight, Wrap::Torus), 5).colors;
        for (cell, site) in sites.iter().enumerate() {
            assert!((flat[cell] - site.x / 400.0 * 4.0).abs() < 1e-9);
            assert!((round[cell] - site.x / 400.0 * 5.0).abs() < 1e-9);
        }
        for wrap in WRAPS {
            let colors = generate(&with(ColorBy::Size, wrap), 5).colors;
            let areas: Vec<f64> = whole_cells(&sites, [400.0, 300.0], wrap, 0.0)
                .iter()
                .map(|c| area(c))
                .collect();
            let (small, large) = (
                colors.iter().position(|&c| c == 0.0),
                colors.iter().position(|&c| c == 4.0),
            );
            assert_eq!(
                areas[small.unwrap()],
                areas.iter().copied().fold(f64::MAX, f64::min)
            );
            assert_eq!(
                areas[large.unwrap()],
                areas.iter().copied().fold(0.0, f64::max)
            );
        }
        // One cell and one color must work too.
        for color_by in [ColorBy::LeftRight, ColorBy::TopBottom, ColorBy::Size] {
            generate(
                &Config {
                    color_by,
                    ..config(1, Wrap::Torus, 1)
                },
                1,
            );
        }
    }

    #[test]
    fn evenness_equalizes_cells() {
        for wrap in WRAPS {
            // The spread of cell areas, relative to their average.
            let spread = |evenness| {
                let config = config(400, wrap, 2);
                let sites = relax(random_sites(&config), [400.0, 300.0], wrap, evenness);
                assert!(sites.iter().all(|p| (0.0..=400.0).contains(&p.x)));
                assert!(sites.iter().all(|p| (0.0..=300.0).contains(&p.y)));
                let cells = whole_cells(&sites, [400.0, 300.0], wrap, 0.0);
                let squares = cells.iter().map(|c| (area(c) / 300.0 - 1.0).powi(2));
                (squares.sum::<f64>() / 400.0).sqrt()
            };
            let spreads = [0.0, 1.0, 3.0, 10.0].map(spread);
            assert!(spreads.is_sorted_by(|a, b| a > b), "{wrap:?} {spreads:?}");
            assert!(spreads[3] < 0.1, "{wrap:?} {spreads:?}");
        }
    }

    #[test]
    fn colors_stay_stable_as_evenness_changes() {
        for wrap in WRAPS {
            let colors = |evenness| {
                let config = Config {
                    evenness,
                    ..config(1000, wrap, 3)
                };
                let diagram = generate(&config, 6);
                assert_eq!(conflicts(&diagram), 0);
                diagram.colors
            };
            let changed = |a: &[f64], b: &[f64]| a.iter().zip(b).filter(|(a, b)| a != b).count();
            let steps: Vec<Vec<f64>> = (0..=15).map(|i| colors(f64::from(i) / 5.0)).collect();
            let changes: Vec<usize> = steps.windows(2).map(|w| changed(&w[0], &w[1])).collect();
            assert!(changes.iter().all(|&n| n < 50), "{wrap:?} {changes:?}");
        }
    }

    #[test]
    fn rounds_corners() {
        let square =
            [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(|(x, y)| Point { x, y });
        // A 1 px gap and a 2 px radius leave a square of 10 - 2 * (1 + 2).
        let (polygon, radius) = round_corners(&square, 1.0, 2.0).unwrap();
        assert_eq!(radius, 2.0);
        assert!((area(&polygon) - 16.0).abs() < 1e-9);
        // The largest radius that fits is 4.
        let (_, radius) = round_corners(&square, 1.0, 50.0).unwrap();
        assert!((3.9..4.0).contains(&radius), "{radius}");
        assert!(round_corners(&square, 5.0, 2.0).is_none());
    }

    #[test]
    fn pebbles_match_across_seams() {
        for points in [1, 2, 5, 200] {
            let config = Config {
                corner_radius: 8.0,
                ..config(points, Wrap::Torus, 6)
            };
            let pebbles = generate(&config, 5).pebbles;
            // Every pebble that crosses an edge needs a copy on the other side.
            for pebble in &pebbles {
                for (axis, side) in [(0, 400.0), (1, 300.0)] {
                    let value = |p: &Point| if axis == 0 { p.x } else { p.y };
                    let start = value(&pebble.polygon[0]);
                    let crosses = pebble.polygon.iter().any(|p| value(p) < 0.0)
                        && pebble.polygon.iter().any(|p| value(p) > 0.0);
                    let copy = pebbles.iter().any(|other| {
                        other.cell == pebble.cell
                            && (value(&other.polygon[0]) - start - side).abs() < 1e-6
                    });
                    assert!(!crosses || copy, "{points} points, cell {}", pebble.cell);
                }
            }
        }
    }

    #[test]
    fn edits_points() {
        let base = config(100, Wrap::Torus, 4);
        let before = generate(&base, 6);
        let mut edited = base.clone();
        let place = |x, y| Position { x, y };
        edited.add_points = vec![place(50.0, 60.0), place(1e6, 0.0)];
        edited.move_point(PointId::Random(7), place(10.0, 20.0));
        edited.move_point(PointId::Random(7), place(30.0, 20.0));
        edited.move_point(PointId::Random(8), place(-1.0, 20.0));
        edited.move_point(PointId::Added(0), place(51.0, 60.0));
        edited.move_point(PointId::Random(9), place(1.0, 1.0));
        edited.delete_point(PointId::Random(9));
        // Neither exists.
        edited.move_point(PointId::Random(5000), place(1.0, 1.0));
        edited.delete_points.push(6000);
        assert_eq!(edited.move_points.len(), 3);

        let points = edit_points(&edited, &before.unedited_points);
        assert_eq!(points.len(), 100);
        let find = |id| points.iter().find(|p| p.0 == id).map(|p| (p.1.x, p.1.y));
        let original = &before.unedited_points[8];
        assert_eq!(find(PointId::Random(7)), Some((30.0, 20.0)));
        assert_eq!(find(PointId::Random(8)), Some((original.x, original.y)));
        assert_eq!(find(PointId::Random(9)), None);
        assert_eq!(find(PointId::Added(0)), Some((51.0, 60.0)));
        assert_eq!(find(PointId::Added(1)), None);

        // Only a few cells change color, and neighbors still differ.
        let after = generate(&edited, 6);
        assert_eq!(conflicts(&after), 0);
        let recolored = points.iter().zip(&after.colors).filter(
            |((id, _), color)| matches!(id, PointId::Random(i) if before.colors[*i] != **color),
        );
        assert!(recolored.count() <= 8);

        // The last point stays.
        edited.add_points.clear();
        edited.delete_points = (0..100).collect();
        assert_eq!(edit_points(&edited, &before.unedited_points).len(), 1);
        generate(&edited, 6);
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
