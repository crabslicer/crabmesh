/** Sample models, made here rather than downloaded. */

type Point = [number, number, number];

export const SAMPLES: Record<string, { name: string; make: () => Blob }> = {
  gear: { name: 'gear.stl', make: gear },
  knot: { name: 'knot.stl', make: knot },
};

function stl(triangles: Point[][]): Blob {
  const view = new DataView(new ArrayBuffer(84 + triangles.length * 50));
  view.setUint32(80, triangles.length, true);
  triangles.forEach((triangle, t) => {
    triangle.flat().forEach((value, i) => view.setFloat32(96 + t * 50 + i * 4, value, true));
  });

  return new Blob([view.buffer]);
}

/** A flat gear with a round bore, standing on edge. */
function gear(): Blob {
  const teeth = 18;
  const steps = teeth * 8;
  const ring = (radius: (step: number) => number, z: number) =>
    Array.from({ length: steps }, (_, i): Point => {
      const angle = (i / steps) * Math.PI * 2;
      return [Math.cos(angle) * radius(i), Math.sin(angle) * radius(i), z];
    });
  const outline = (i: number) => [34, 34, 34, 35.5, 40, 40, 40, 35.5][i % 8];
  const bore = () => 12;

  const [front, back] = [7, -7].map((z) => ({ outer: ring(outline, z), inner: ring(bore, z) }));
  const triangles: Point[][] = [];
  const band = (a: Point[], b: Point[]) => {
    for (let i = 0; i < steps; i++) {
      const next = (i + 1) % steps;
      triangles.push([a[i], b[i], b[next]], [a[i], b[next], a[next]]);
    }
  };
  band(front.inner, front.outer);
  band(front.outer, back.outer);
  band(back.outer, back.inner);
  band(back.inner, front.inner);

  return stl(triangles);
}

/** A trefoil knot: 2000 rings of 100 points. */
function knot(): Blob {
  const [rings, sides] = [2000, 100];
  const center = (t: number): Point => [
    (Math.sin(t) + 2 * Math.sin(2 * t)) * 12,
    (Math.cos(t) - 2 * Math.cos(2 * t)) * 12,
    -Math.sin(3 * t) * 12,
  ];
  const subtract = (a: Point, b: Point): Point => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const cross = (a: Point, b: Point): Point => [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
  const unit = (a: Point): Point => {
    const length = Math.hypot(...a);
    return [a[0] / length, a[1] / length, a[2] / length];
  };

  const points = Array.from({ length: rings }, (_, r) => {
    const t = (r / rings) * Math.PI * 2;
    const middle = center(t);
    const along = unit(subtract(center(t + 0.001), middle));
    const side = unit(cross(along, [0, 0, 1]));
    const up = cross(side, along);
    return Array.from({ length: sides }, (_, s): Point => {
      const angle = (s / sides) * Math.PI * 2;
      const [x, y] = [Math.cos(angle) * 7, Math.sin(angle) * 7];
      return [0, 1, 2].map((i) => middle[i] + side[i] * x + up[i] * y) as Point;
    });
  });

  const triangles: Point[][] = [];
  for (let r = 0; r < rings; r++) {
    const [ring, following] = [points[r], points[(r + 1) % rings]];
    for (let s = 0; s < sides; s++) {
      const next = (s + 1) % sides;
      triangles.push([ring[s], following[next], following[s]], [ring[s], ring[next], following[next]]);
    }
  }

  return stl(triangles);
}
