/** Sample models, made here rather than downloaded. */
import { zip } from './zip';

type Point = [number, number, number];

export const SAMPLES: Record<string, { name: string; make: () => Blob }> = {
  gear: { name: 'gear.stl', make: gear },
  knot: { name: 'knot.stl', make: knot },
  train: { name: 'gear-train.3mf', make: train },
  vase: { name: 'vase.3mf', make: vase },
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
  return stl(gearTriangles());
}

function gearTriangles(): Point[][] {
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

  return triangles;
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
      triangles.push([ring[s], following[s], following[next]], [ring[s], following[next], ring[next]]);
    }
  }

  return stl(triangles);
}

/** Three gears that mesh, on pins in a base plate. The outer two are one object, placed twice. */
function train(): Blob {
  const distance = 75;
  const circle = (radius: number, x = 0, from = 0, to = 2 * Math.PI, steps = 64) =>
    Array.from({ length: steps }, (_, i) => {
      const angle = from + ((to - from) * i) / steps;
      return [x + Math.cos(angle) * radius, Math.sin(angle) * radius];
    });
  const quarter = Math.PI / 2;
  const plate = [
    ...circle(45, distance, -quarter, quarter, 48),
    ...circle(45, -distance, quarter, 3 * quarter, 48),
  ];
  const turned = (degrees: number, x: number, z: number) => {
    const [cos, sin] = [Math.cos((degrees * Math.PI) / 180), Math.sin((degrees * Math.PI) / 180)];
    return `transform="${cos} ${sin} 0 ${-sin} ${cos} 0 0 0 1 ${x} 0 ${z}"`;
  };

  // The middle gear has a tooth where its neighbours have a gap.
  const [tooth, gap] = [-12.5, -2.5];
  const model = `<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
<resources>
<basematerials id="1">
<base name="Orange" displaycolor="#E2562C"/>
<base name="Blue" displaycolor="#3B7DD8"/>
<base name="Slate" displaycolor="#5B6B70"/>
</basematerials>
<object id="2" pid="1" pindex="0">${mesh(gearTriangles())}</object>
<object id="3" pid="1" pindex="1">${mesh(gearTriangles())}</object>
<object id="4" pid="1" pindex="2">${mesh(prism(plate, 0, 6))}</object>
<object id="5" pid="1" pindex="2">${mesh(prism(circle(11), 3, 26))}</object>
<object id="6"><components>
<component objectid="4"/>
${[-distance, 0, distance].map((x) => `<component objectid="5" ${turned(0, x, 0)}/>`).join('\n')}
</components></object>
</resources>
<build>
<item objectid="6"/>
<item objectid="2" ${turned(gap, -distance, 15)}/>
<item objectid="3" ${turned(tooth, 0, 15)}/>
<item objectid="2" ${turned(gap, distance, 15)}/>
</build>
</model>`;

  return new Blob([zip('3D/3dmodel.model', new TextEncoder().encode(model))]);
}

/** A twisted vase whose colours flow into each other. */
function vase(): Blob {
  const [rings, sides, wall] = [96, 144, 2];
  const height = 120;
  const radius = (h: number) => 26 + 12 * Math.sin(h * 5.2 + 0.4) + 4 * h;
  const wave = (h: number, angle: number) => 1 + 0.09 * Math.cos(8 * (angle + h * 1.6));

  // Up the outside, and down the inside to a floor.
  const heights = Array.from({ length: rings }, (_, i) => i / (rings - 1));
  const profile = [
    ...heights.map((h) => ({ h, inset: 0 })),
    ...heights.map((h) => ({ h: Math.max(h, 0.03), inset: wall })).reverse(),
  ];
  const points: Point[] = profile.flatMap(({ h, inset }) =>
    Array.from({ length: sides }, (_, s): Point => {
      const angle = (s / sides) * 2 * Math.PI;
      const r = radius(h) * wave(h, angle) - inset;
      return [Math.cos(angle) * r, Math.sin(angle) * r, h * height];
    }),
  );
  const [below, floor] = [points.length, points.length + 1];
  points.push([0, 0, 0], [0, 0, 0.03 * height]);

  const triangles: number[][] = [];
  const last = (profile.length - 1) * sides;
  for (let s = 0; s < sides; s++) {
    const next = (s + 1) % sides;
    for (let at = 0; at < last; at += sides) {
      triangles.push([at + s, at + next, at + sides + next], [at + s, at + sides + next, at + sides + s]);
    }
    triangles.push([below, next, s], [floor, last + s, last + next]);
  }

  // One colour for each point, from teal through yellow to red.
  const stops = [[24, 78, 119], [30, 150, 142], [244, 200, 80], [226, 86, 44]];
  const color = ([x, y, z]: Point) => {
    const at = Math.min(Math.max(z / height + 0.08 * Math.sin(3 * Math.atan2(y, x)), 0), 0.9999) * 3;
    const [from, to] = [stops[Math.floor(at)], stops[Math.floor(at) + 1]];
    const parts = from.map((c, i) => Math.round(c + (to[i] - c) * (at % 1)));
    return `#${parts.map((c) => c.toString(16).padStart(2, '0')).join('')}`;
  };
  const model = `<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:m="http://schemas.microsoft.com/3dmanufacturing/material/2015/02">
<resources>
<m:colorgroup id="1">${points.map((p) => `<m:color color="${color(p)}"/>`).join('')}</m:colorgroup>
<object id="2" pid="1" pindex="0"><mesh>
<vertices>${points.map(([x, y, z]) => `<vertex x="${x.toFixed(3)}" y="${y.toFixed(3)}" z="${z.toFixed(3)}"/>`).join('')}</vertices>
<triangles>${triangles.map(([a, b, c]) => `<triangle v1="${a}" v2="${b}" v3="${c}" pid="1" p1="${a}" p2="${b}" p3="${c}"/>`).join('')}</triangles>
</mesh></object>
</resources>
<build><item objectid="2"/></build>
</model>`;

  return new Blob([zip('3D/3dmodel.model', new TextEncoder().encode(model))]);
}

/** An upright solid. The outline goes anticlockwise around the origin, which sees all of it. */
function prism(outline: number[][], bottom: number, top: number): Point[][] {
  return outline.flatMap(([ax, ay], i) => {
    const [bx, by] = outline[(i + 1) % outline.length];
    const [a, b, c, d]: Point[] = [
      [ax, ay, bottom],
      [bx, by, bottom],
      [bx, by, top],
      [ax, ay, top],
    ];
    return [
      [a, b, c],
      [a, c, d],
      [[0, 0, top], d, c],
      [[0, 0, bottom], b, a],
    ];
  });
}

/** 3MF lists each vertex once and refers to it by number. */
function mesh(triangles: Point[][]): string {
  const ids = new Map<string, number>();
  const faces = triangles.map((triangle) => {
    const corners = triangle.map(([x, y, z]) => {
      const vertex = `<vertex x="${x.toFixed(4)}" y="${y.toFixed(4)}" z="${z.toFixed(4)}"/>`;
      if (!ids.has(vertex)) ids.set(vertex, ids.size);
      return ids.get(vertex);
    });
    return `<triangle v1="${corners[0]}" v2="${corners[1]}" v3="${corners[2]}"/>`;
  });

  return `<mesh><vertices>${[...ids.keys()].join('')}</vertices><triangles>${faces.join('')}</triangles></mesh>`;
}
