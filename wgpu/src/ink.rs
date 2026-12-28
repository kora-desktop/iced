//! Which parts of a blurred picture hold anything.
//!
//! A ring or a wave leaves most of its box empty, and a blur costs the same on an empty pixel.
use crate::core::{Point, Size, Transformation};
use crate::graphics::Mesh;
use crate::triangle::{Batch, Item};

/// The side of a tile, in pixels.
const TILE: i32 = 32;

/// Left, top, right and bottom, in pixels.
pub type Part = [i32; 4];

/// The parts of a picture of `size` pixels that hold anything once what `batches` draw on it is
/// spread by `reach`. They overlap none of each other and may leave the picture by that reach.
pub fn parts<'a>(
    batches: impl Iterator<Item = &'a Batch>,
    size: Size<u32>,
    reach: u32,
    scale_factor: f32,
) -> Vec<Part> {
    // A triangle takes a pixel more on each side, for how the device rounds.
    let reach = reach as i32 + 2;
    let (width, height) = (size.width as i32, size.height as i32);
    let tiles = |length: i32| (length + 2 * reach + TILE - 1) / TILE;
    let (columns, rows) = (tiles(width), tiles(height));

    if columns.min(rows) < 4 {
        return vec![[-reach, -reach, width + reach, height + reach]];
    }

    let mut grid = Grid {
        columns: columns as usize,
        rows: rows as usize,
        taken: vec![false; (columns * rows) as usize],
        reach: reach as f32,
    };
    for item in batches.flat_map(|batch| batch.iter()) {
        let (transformation, meshes) = match item {
            Item::Group {
                transformation,
                meshes,
            } => (*transformation, &meshes[..]),
            Item::Cached {
                transformation,
                cache,
            } => (*transformation, cache.batch()),
        };
        for mesh in meshes {
            let placed = Transformation::scale(scale_factor) * transformation;
            let placed = placed * mesh.transformation();
            match mesh {
                Mesh::Solid { buffers, .. } => {
                    grid.draw(&buffers.vertices, &buffers.indices, placed, |v| v.position);
                }
                Mesh::Gradient { buffers, .. } => {
                    grid.draw(&buffers.vertices, &buffers.indices, placed, |v| v.position);
                }
            }
        }
    }
    grid.parts(-reach)
}

struct Grid {
    columns: usize,
    rows: usize,
    taken: Vec<bool>,
    reach: f32,
}

impl Grid {
    /// Takes the tiles around each triangle.
    fn draw<V>(
        &mut self,
        vertices: &[V],
        indices: &[u32],
        placed: Transformation,
        position: impl Fn(&V) -> [f32; 2],
    ) {
        let corner = Point::ORIGIN * placed;
        let across = Point::new(1.0, 1.0) * placed - corner;
        // To tiles, whose first one starts a reach before the picture.
        let tiles = |from: f32, to: f32, scale: f32, start: f32, count: usize| {
            let (a, b) = (from * scale + start, to * scale + start);
            let tile = |at: f32| ((at / TILE as f32).floor().max(0.0) as usize).min(count);

            tile(a.min(b))..(tile(a.max(b) + 2.0 * self.reach) + 1).min(count)
        };

        for triangle in indices.chunks_exact(3) {
            let [Some(a), Some(b), Some(c)] =
                [0, 1, 2].map(|at| vertices.get(triangle[at] as usize).map(&position))
            else {
                continue;
            };
            let around = |axis: usize| {
                (
                    a[axis].min(b[axis]).min(c[axis]),
                    a[axis].max(b[axis]).max(c[axis]),
                )
            };
            let ((left, right), (top, bottom)) = (around(0), around(1));
            let columns = tiles(left, right, across.x, corner.x, self.columns);
            for row in tiles(top, bottom, across.y, corner.y, self.rows) {
                let start = row * self.columns;
                self.taken[start + columns.start.min(columns.end)..start + columns.end].fill(true);
            }
        }
    }

    /// The tiles taken, joined along each row and then down where rows are alike.
    fn parts(&self, start: i32) -> Vec<Part> {
        let at = |tile: usize| start + tile as i32 * TILE;
        let mut parts: Vec<Part> = Vec::new();
        let mut above = 0;

        for row in 0..self.rows {
            let first = parts.len();
            let taken = &self.taken[row * self.columns..(row + 1) * self.columns];
            let mut column = 0;
            while column < self.columns {
                let length = taken[column..].iter().take_while(|taken| **taken).count();
                if length == 0 {
                    column += 1;
                    continue;
                }
                parts.push([at(column), at(row), at(column + length), at(row + 1)]);
                column += length;
            }

            let alike = first - above == parts.len() - first
                && parts[above..first]
                    .iter()
                    .zip(&parts[first..])
                    .all(|(a, b)| a[0] == b[0] && a[2] == b[2]);
            if alike {
                for part in &mut parts[above..first] {
                    part[3] = at(row + 1);
                }
                parts.truncate(first);
            } else {
                above = first;
            }
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Rectangle;
    use crate::graphics::color;
    use crate::graphics::mesh::{Indexed, SolidVertex2D};

    /// Triangles around a circle of `radius`, in a picture twice as wide.
    fn ring(radius: f32) -> Batch {
        let color = color::pack(crate::core::Color::WHITE);
        let vertices: Vec<_> = (0..200)
            .map(|index| {
                let angle = (index / 2) as f32 / 100.0 * std::f32::consts::TAU;
                let radius = radius - (index % 2) as f32 * 3.0;
                SolidVertex2D {
                    position: [200.0 + angle.cos() * radius, 200.0 + angle.sin() * radius],
                    color,
                }
            })
            .collect();
        let indices = (0..200u32)
            .flat_map(|index| [index, (index + 1) % 200, (index + 2) % 200])
            .collect();

        vec![Item::Group {
            transformation: Transformation::IDENTITY,
            meshes: [Mesh::Solid {
                buffers: Indexed { vertices, indices },
                transformation: Transformation::IDENTITY,
                clip_bounds: Rectangle::with_size(Size::INFINITE),
            }]
            .into(),
        }]
    }

    #[test]
    fn the_parts_of_a_ring_hold_it_and_leave_its_middle_out() {
        let batch = ring(200.0);
        let parts = parts([&batch].into_iter(), Size::new(800, 800), 5, 2.0);

        let holds = |x: f32, y: f32| {
            parts
                .iter()
                .filter(|[left, top, right, bottom]| {
                    (*left as f32..*right as f32).contains(&x)
                        && (*top as f32..*bottom as f32).contains(&y)
                })
                .count()
        };
        for step in 0..720 {
            let angle = (step as f32 / 2.0).to_radians();
            for radius in [389.0, 397.0, 404.0] {
                let (x, y) = (400.0 + angle.cos() * radius, 400.0 + angle.sin() * radius);
                assert_eq!(holds(x, y), 1, "at {x}, {y}");
            }
        }
        assert_eq!(holds(400.0, 400.0), 0);

        let area: i32 = parts.iter().map(|[l, t, r, b]| (r - l) * (b - t)).sum();
        assert!(
            area < 800 * 800 / 2,
            "{area} pixels in {} parts",
            parts.len()
        );
    }

    #[test]
    fn a_small_picture_is_one_part() {
        let batch = ring(10.0);

        assert_eq!(
            parts([&batch].into_iter(), Size::new(40, 300), 3, 1.0),
            [[-5, -5, 45, 305]]
        );
    }
}
