//! Which triangles of a drawing recorded anew each frame changed since the last one.
use crate::core::{Rectangle, Transformation};
use crate::graphics::Mesh;
use crate::graphics::mesh::Indexed;

/// The most rectangles one mesh's changes take; past it, the last one grows.
const MOST: usize = 32;

/// Where `meshes` are drawn, each inside its clip.
pub fn areas(
    meshes: &[Mesh],
    transformation: Transformation,
    scale_factor: f32,
) -> impl Iterator<Item = Rectangle> + '_ {
    meshes.iter().filter_map(move |mesh| {
        let all = match mesh {
            Mesh::Solid { buffers, .. } => around(buffers.vertices.iter().map(|v| v.position)),
            Mesh::Gradient { buffers, .. } => around(buffers.vertices.iter().map(|v| v.position)),
        }?;

        drawn(all, mesh, transformation, scale_factor)
    })
}

/// Adds where `previous` and `current`, the meshes a layer drew at the same place in its order,
/// differ to `damage`.
pub fn damage(
    (previous, transformation_before): (&[Mesh], Transformation),
    (current, transformation): (&[Mesh], Transformation),
    scale_factor: f32,
    damage: &mut Vec<Rectangle>,
) {
    let both = |before: &[Mesh], meshes: &[Mesh], damage: &mut Vec<Rectangle>| {
        damage.extend(areas(before, transformation_before, scale_factor));
        damage.extend(areas(meshes, transformation, scale_factor));
    };

    if transformation_before != transformation {
        both(previous, current, damage);
        return;
    }

    let shared = previous.len().min(current.len());
    both(&previous[shared..], &current[shared..], damage);

    for (before, mesh) in previous.iter().zip(current) {
        let placed_alike = before.transformation() == mesh.transformation()
            && before.clip_bounds() == mesh.clip_bounds();
        let changed = match (before, mesh) {
            (Mesh::Solid { buffers: a, .. }, Mesh::Solid { buffers: b, .. }) if placed_alike => {
                changes(a, b, |vertex| vertex.position)
            }
            (Mesh::Gradient { buffers: a, .. }, Mesh::Gradient { buffers: b, .. })
                if placed_alike =>
            {
                changes(a, b, |vertex| vertex.position)
            }
            _ => {
                both(
                    std::slice::from_ref(before),
                    std::slice::from_ref(mesh),
                    damage,
                );
                continue;
            }
        };
        damage.extend(
            changed
                .into_iter()
                .filter_map(|area| drawn(area, mesh, transformation, scale_factor)),
        );
    }
}

/// The pixels, in logical ones, that what `mesh` has in `area` can be drawn on.
fn drawn(
    area: Rectangle,
    mesh: &Mesh,
    transformation: Transformation,
    scale_factor: f32,
) -> Option<Rectangle> {
    // A mesh is moved by less than a pixel, to put its clip on the grid.
    (area * mesh.transformation() * transformation)
        .expand(2.0 / scale_factor)
        .intersection(&(mesh.clip_bounds() * transformation))
}

/// Around the triangles that only one of `before` and `after` has.
fn changes<V: bytemuck::Pod>(
    before: &Indexed<V>,
    after: &Indexed<V>,
    position: impl Fn(&V) -> [f32; 2],
) -> Vec<Rectangle> {
    let (from, to) = (&before.vertices[..], &after.vertices[..]);
    let mut found = Found::default();
    let corners = |vertices: &[V], triangle: &[u32]| {
        around(
            triangle
                .iter()
                .filter_map(|index| vertices.get(*index as usize))
                .map(&position),
        )
    };

    let head = alike(from, to);

    // The same shapes, of which some moved or have another color.
    if from.len() == to.len() && before.indices == after.indices {
        if head == from.len() {
            return Vec::new();
        }

        let moved: Vec<bool> = from
            .iter()
            .zip(to)
            .map(|(a, b)| bytemuck::bytes_of(a) != bytemuck::bytes_of(b))
            .collect();

        // Looking at each triangle costs more than it can save.
        if moved.iter().filter(|moved| **moved).count() * 2 > moved.len() {
            return around(from.iter().chain(to).map(position))
                .into_iter()
                .collect();
        }

        for triangle in before.indices.chunks(3) {
            if triangle
                .iter()
                .any(|index| moved.get(*index as usize).is_none_or(|moved| *moved))
            {
                found.extend(corners(from, triangle));
                found.extend(corners(to, triangle));
            }
        }
        return found.0;
    }

    // Shapes came or went: those before and after them are the same.
    let tail = alike_at_end(&from[head..], &to[head..]);
    let triangles = before.indices.len().min(after.indices.len()) / 3;
    let first = before
        .indices
        .chunks(3)
        .zip(after.indices.chunks(3))
        .take_while(|(a, b)| a == b && a.iter().all(|index| (*index as usize) < head))
        .count();
    let last = before
        .indices
        .rchunks(3)
        .zip(after.indices.rchunks(3))
        .take(triangles - first)
        .take_while(|(a, b)| {
            a.iter().zip(*b).all(|(a, b)| {
                let (a, b) = (*a as usize, *b as usize);
                a < from.len()
                    && b < to.len()
                    && from.len() - a == to.len() - b
                    && from.len() - a <= tail
            })
        })
        .count();

    for (mesh, vertices) in [(before, from), (after, to)] {
        for triangle in mesh.indices[first * 3..mesh.indices.len() - last * 3].chunks(3) {
            found.extend(corners(vertices, triangle));
        }
    }
    found.0
}

/// Rectangles around triangles, one for those that touch.
#[derive(Default)]
struct Found(Vec<Rectangle>);

impl Found {
    fn extend(&mut self, area: Option<Rectangle>) {
        let Some(area) = area else { return };
        // A triangle shares an edge with one a little before it.
        let touches = |other: &Rectangle| other.expand(1.0).intersects(&area);
        let near = self.0.iter().rposition(touches);

        match near.or((self.0.len() == MOST).then_some(MOST - 1)) {
            Some(index) => self.0[index] = self.0[index].union(&area),
            None => self.0.push(area),
        }
    }
}

/// How many items `a` and `b` start with alike.
fn alike<T: bytemuck::Pod>(a: &[T], b: &[T]) -> usize {
    const AT_ONCE: usize = 64;

    let blocks = a
        .chunks_exact(AT_ONCE)
        .zip(b.chunks_exact(AT_ONCE))
        .take_while(|(a, b)| same(a, b))
        .count()
        * AT_ONCE;

    blocks
        + a[blocks..]
            .iter()
            .zip(&b[blocks..])
            .take_while(|(a, b)| bytemuck::bytes_of(*a) == bytemuck::bytes_of(*b))
            .count()
}

/// How many items `a` and `b` end with alike.
fn alike_at_end<T: bytemuck::Pod>(a: &[T], b: &[T]) -> usize {
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(a, b)| bytemuck::bytes_of(*a) == bytemuck::bytes_of(*b))
        .count()
}

fn same<T: bytemuck::Pod>(a: &[T], b: &[T]) -> bool {
    bytemuck::cast_slice::<T, u8>(a) == bytemuck::cast_slice::<T, u8>(b)
}

/// The box around `points`.
fn around(points: impl Iterator<Item = [f32; 2]>) -> Option<Rectangle> {
    let [left, top, right, bottom] = points.fold(None, |around: Option<[f32; 4]>, [x, y]| {
        let [left, top, right, bottom] = around.unwrap_or([x, y, x, y]);

        Some([left.min(x), top.min(y), right.max(x), bottom.max(y)])
    })?;

    Some(Rectangle {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Point;
    use crate::graphics::color;
    use crate::graphics::mesh::SolidVertex2D;

    /// Squares of 10 by 10, two triangles each, at these corners.
    fn squares(corners: &[(f32, f32)]) -> Indexed<SolidVertex2D> {
        let mut mesh = Indexed {
            vertices: Vec::new(),
            indices: Vec::new(),
        };
        for (x, y) in corners {
            let first = mesh.vertices.len() as u32;
            for (dx, dy) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)] {
                mesh.vertices.push(SolidVertex2D {
                    position: [x + dx, y + dy],
                    color: color::pack(crate::core::Color::BLACK),
                });
            }
            mesh.indices
                .extend([0, 1, 2, 2, 3, 0].map(|index| first + index));
        }
        mesh
    }

    fn square(x: f32, y: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), crate::core::Size::new(10.0, 10.0))
    }

    fn changed(before: &[(f32, f32)], after: &[(f32, f32)]) -> Vec<Rectangle> {
        changes(&squares(before), &squares(after), |vertex| vertex.position)
    }

    const ROW: [(f32, f32); 5] = [
        (0.0, 0.0),
        (50.0, 0.0),
        (100.0, 0.0),
        (150.0, 0.0),
        (200.0, 0.0),
    ];

    #[test]
    fn the_same_drawing_changes_nothing() {
        assert_eq!(changed(&ROW, &ROW), Vec::new());
    }

    #[test]
    fn a_shape_that_moves_changes_where_it_was_and_is() {
        let mut after = ROW;
        after[1] = (50.0, 40.0);

        assert_eq!(
            changed(&ROW, &after),
            vec![square(50.0, 0.0), square(50.0, 40.0)]
        );
    }

    #[test]
    fn a_shape_that_comes_or_goes_changes_its_own_place() {
        let less: Vec<_> = ROW.into_iter().filter(|(x, _)| *x != 100.0).collect();

        assert_eq!(changed(&ROW, &less), vec![square(100.0, 0.0)]);
        assert_eq!(changed(&less, &ROW), vec![square(100.0, 0.0)]);
        assert_eq!(changed(&ROW, &ROW[..4]), vec![square(200.0, 0.0)]);
        assert_eq!(changed(&ROW[1..], &ROW), vec![square(0.0, 0.0)]);
    }

    #[test]
    fn shapes_drawn_in_another_order_change() {
        let mut after = ROW;
        after.swap(1, 2);

        assert_eq!(
            changed(&ROW, &after),
            vec![square(50.0, 0.0), square(100.0, 0.0)]
        );
    }
}
