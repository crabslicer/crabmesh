// The WebAssembly module, used as a web page would. Needs web/engine: run build-engine.sh first.
import { beforeAll, describe, expect, test } from 'bun:test';

import init, { Model, Reader } from '../engine/crabmesh_web';
import { SAMPLES } from '../src/samples';
import { zip } from '../src/zip';

const bytesOf = async (blob: Blob) => new Uint8Array(await blob.arrayBuffer());
const textOf = (bytes: Uint8Array, from: number, to: number) => new TextDecoder().decode(bytes.slice(from, to));

const OBJ = new TextEncoder().encode('v 0 0 0\nv 1 0 0\nv 0 2 0\nusemtl red\nf 1 2 3\n');
const MTL = new TextEncoder().encode('newmtl red\nKd 1 0 0\n');

beforeAll(async () => {
  await init({ module_or_path: await Bun.file(new URL('../engine/crabmesh_web_bg.wasm', import.meta.url)).arrayBuffer() });
});

describe('Reader', () => {
  test('gives the same GLB however the file is cut up', async () => {
    const bytes = await bytesOf(SAMPLES.gear.make());
    const convert = (piece: number) => {
      const reader = new Reader('stl', undefined, true);
      for (let at = 0; at < bytes.length; at += piece) reader.push(bytes.subarray(at, at + piece));
      const model = reader.finish(false);
      const glb = model.toGlb(true);
      model.free();
      return glb;
    };

    const whole = convert(bytes.length);
    expect(textOf(whole, 0, 4)).toBe('glTF');
    expect(convert(33)).toEqual(whole);
  });

  test('simplifies a large model, unless told not to', async () => {
    const bytes = await bytesOf(SAMPLES.knot.make());
    const triangles = (simplify: boolean) => {
      const reader = new Reader('stl', undefined, simplify);
      reader.push(bytes);
      const model = reader.finish(false);
      expect(model.sourceTriangles).toBe(400_000);
      const count = model.triangles;
      model.free();
      return count;
    };

    expect(triangles(true)).toBeLessThanOrEqual(80_000);
    expect(triangles(false)).toBe(400_000);
  });

  test('throws an Error with a readable message', () => {
    const reader = new Reader('stl', undefined, true);
    reader.push(new TextEncoder().encode('junk'));
    expect(() => reader.finish(false)).toThrow('not an STL file');
  });
});

describe('Model', () => {
  test('reads OBJ with its materials, and can turn it upright', () => {
    const flat = new Model(OBJ, 'part.OBJ', MTL, false, true);
    expect([...flat.size]).toEqual([1, 2, 0]);
    expect(flat.takesColor).toBe(false);
    expect(new TextDecoder().decode(flat.toGlb(false))).toContain('"name":"red"');
    flat.free();

    const turned = new Model(OBJ, 'part.obj', undefined, true, true);
    expect([...turned.size]).toEqual([1, 0, 2]);
    expect(turned.takesColor).toBe(true);
    turned.free();
  });

  test('opens its own GLB again', () => {
    const model = new Model(OBJ, 'part.obj', undefined, false, true);
    const again = new Model(model.toGlb(true), 'part.glb', undefined, false, true);
    expect(again.triangles).toBe(1);
    model.free();
    again.free();
  });

  test('draws pictures of the size asked for', () => {
    const model = new Model(OBJ, 'part.obj', undefined, false, true);
    const png = model.toPng(40, 30, '0deg 90deg auto');
    expect(textOf(png, 1, 4)).toBe('PNG');
    expect(new DataView(png.buffer, png.byteOffset).getUint32(16)).toBe(40);

    const pixels = model.toPixels(40, 30, '0deg 90deg auto', 1);
    expect(pixels.length).toBe(40 * 30 * 4);
    expect(pixels.some((value) => value > 0)).toBe(true);
    expect(() => model.toPng(40, 30, 'sideways')).toThrow('camera orbit');
    model.free();
  });

  test('changes its look, but not its GLB', () => {
    const model = new Model(OBJ, 'part.obj', undefined, false, true);
    const draw = () => model.toPixels(40, 30, '0deg 90deg auto', 1);
    const [plain, glb] = [draw(), model.toGlb(true)];

    model.setLook('edges', '#e2562c', true);
    expect(draw()).not.toEqual(plain);
    expect(model.toGlb(true)).toEqual(glb);

    model.setLook('solid', undefined, false);
    expect(draw()).toEqual(plain);
    expect(() => model.setLook('fancy', undefined, false)).toThrow("unknown style 'fancy'");
    model.free();
  });

  test('knows the original, also after simplifying', async () => {
    const reader = new Reader('stl', undefined, true);
    reader.push(await bytesOf(SAMPLES.gear.make()));
    const gear = reader.finish(false);
    expect(gear.triangles).toBeLessThan(gear.sourceTriangles);
    expect(gear.watertight).toBe(true);
    expect(gear.volume).toBeCloseTo(52_839, 0);
    expect(gear.area).toBeCloseTo(13_720.5, 0);
    gear.free();

    const open = new Model(OBJ, 'part.obj', undefined, false, true);
    expect([open.area, open.volume, open.watertight]).toEqual([1, undefined, false]);
    open.free();
  });

  test('draws sheets and turntables', () => {
    const model = new Model(OBJ, 'part.obj', undefined, false, true);
    const width = (png: Uint8Array) => new DataView(png.buffer, png.byteOffset).getUint32(16);
    expect(width(model.toSheet(40, 30, 'iso,front,right,top'))).toBe(80);
    const turn = model.toTurntable(40, 30, '0deg 75deg auto', 3, 1);
    expect(width(turn)).toBe(40);
    expect(textOf(turn, 0, 100)).toContain('acTL');
    expect(() => model.toSheet(40, 30, 'sideways')).toThrow('camera orbit');
    model.free();
  });

  test('reads 3MF, which knows its unit and which way is up', async () => {
    const model = `<model unit="centimeter"><resources><object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/>
      <vertex x="4" y="0" z="0"/><vertex x="0" y="3" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/>
      </triangles></mesh></object></resources><build><item objectid="1"/></build></model>`;
    const bytes = zip('3D/3dmodel.model', new TextEncoder().encode(model));

    const plate = new Model(bytes, 'plate.3mf', undefined, undefined, true);
    expect([[...plate.size], plate.unit, plate.area]).toEqual([[40, 0, 30], 'mm', 600]);
    plate.free();

    const unturned = new Model(bytes, 'plate.3mf', undefined, false, true);
    expect([...unturned.size]).toEqual([40, 30, 0]);
    unturned.free();

    expect(() => new Model(bytes.slice(0, 90), 'plate.3mf', undefined, undefined, true)).toThrow('not a 3MF file');
  });

  test('covers an OBJ with its image', async () => {
    const mtl = new TextEncoder().encode('newmtl a\nmap_Kd textures/four.jpg\n');
    const obj = 'v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl a\nf 1/1 2/2 3/3\n';
    const image = await bytesOf(Bun.file(new URL('../../crates/crabmesh/tests/four.jpg', import.meta.url)));
    const reader = new Reader('a.obj', mtl, true);
    expect(reader.images).toEqual(['textures/four.jpg']);
    expect([reader.addImage('other.jpg', image), reader.addImage('four.jpg', image)]).toEqual([false, true]);
    reader.push(new TextEncoder().encode(obj));
    const model = reader.finish();
    expect(model.toGlb(true).length).toBeGreaterThan(image.length);
    model.free();
  });

  test('refuses other formats', () => {
    expect(() => new Model(OBJ, 'part.step', undefined, false, true)).toThrow("unsupported format 'step'");
  });
});

describe('sample models', () => {
  test('the gear train has colours, a unit and solid parts', async () => {
    const { name, make } = SAMPLES.train;
    const model = new Model(await bytesOf(make()), name, undefined, undefined, true);
    expect([model.watertight, model.takesColor, model.unit]).toEqual([true, false, 'mm']);
    // The plate decides the size, and the pins the height: Z has become Y.
    expect([...model.size].map(Math.round)).toEqual([240, 26, 90]);
    // Three gears, of which one weighs in at 52,839 mm³, a plate and three pins.
    const plate = (Math.PI * 45 ** 2 + 150 * 90) * 6;
    const pins = 3 * Math.PI * 11 ** 2 * 23;
    expect(Math.abs(model.volume! / (3 * 52_839 + plate + pins) - 1)).toBeLessThan(0.005);
    model.free();
  });

  test('the vase has colours of its own and is solid', async () => {
    const { name, make } = SAMPLES.vase;
    const model = new Model(await bytesOf(make()), name, undefined, undefined, true);
    expect([model.watertight, model.takesColor]).toEqual([true, false]);
    expect(textOf(model.toGlb(false), 0, 4000)).toContain('COLOR_0');
    model.free();
  });

  const stls = Object.entries(SAMPLES).filter(([, sample]) => sample.name.endsWith('.stl'));
  test.each(stls)('%s is closed, with every edge shared by two triangles', async (_, sample) => {
    const bytes = await bytesOf(sample.make());
    const view = new DataView(bytes.buffer);
    const count = view.getUint32(80, true);

    // Six times the volume, which is only positive when the faces point outwards.
    let volume = 0;
    for (let t = 0; t < count; t++) {
      const [ax, ay, az, bx, by, bz, cx, cy, cz] = Array.from({ length: 9 }, (_, i) =>
        view.getFloat32(96 + t * 50 + i * 4, true),
      );
      volume += ax * (by * cz - bz * cy) + ay * (bz * cx - bx * cz) + az * (bx * cy - by * cx);
    }
    expect(volume).toBeGreaterThan(0);

    expect(bytes.length).toBe(84 + count * 50);

    // Each edge must be walked once in each direction, which also means all faces point the same way.
    const ids = new Map<string, number>();
    const edges = new Set<number>();
    let doubled = 0;
    for (let t = 0; t < count; t++) {
      const corners = [0, 1, 2].map((v) => {
        const at = 96 + t * 50 + v * 12;
        const key = [0, 4, 8].map((o) => view.getFloat32(at + o, true)).join();
        if (!ids.has(key)) ids.set(key, ids.size);
        return ids.get(key)!;
      });
      for (let i = 0; i < 3; i++) {
        const edge = corners[i] * 1e7 + corners[(i + 1) % 3];
        if (edges.has(edge)) doubled++;
        edges.add(edge);
      }
    }
    let open = 0;
    for (const edge of edges) if (!edges.has((edge % 1e7) * 1e7 + Math.floor(edge / 1e7))) open++;

    expect({ doubled, open }).toEqual({ doubled: 0, open: 0 });
  });

  test('builds beam lattices, which have no known area', () => {
    const xml =
      '<model unit="millimeter" xmlns="c" xmlns:b="b"><resources><object id="1"><mesh><vertices>' +
      '<vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/></vertices><b:beamlattice radius="1" cap="butt"><b:beams>' +
      '<b:beam v1="0" v2="1"/></b:beams></b:beamlattice></mesh></object></resources><build><item objectid="1"/></build></model>';
    const file = zip('3D/3dmodel.model', new TextEncoder().encode(xml));
    const model = new Model(file, 'rod.3mf', undefined, undefined, true);
    expect(model.size[0]).toBe(10);
    expect([model.area, model.volume, model.watertight]).toEqual([undefined, undefined, true]);
    model.free();
  });
});
