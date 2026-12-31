// The WebAssembly module, used as a web page would. Needs web/engine: run build-engine.sh first.
import { beforeAll, describe, expect, test } from 'bun:test';

import init, { Model, StlReader } from '../engine/crabmesh_web';
import { SAMPLES } from '../src/samples';

const bytesOf = async (blob: Blob) => new Uint8Array(await blob.arrayBuffer());
const textOf = (bytes: Uint8Array, from: number, to: number) => new TextDecoder().decode(bytes.slice(from, to));

const OBJ = new TextEncoder().encode('v 0 0 0\nv 1 0 0\nv 0 2 0\nusemtl red\nf 1 2 3\n');
const MTL = new TextEncoder().encode('newmtl red\nKd 1 0 0\n');

beforeAll(async () => {
  await init({ module_or_path: await Bun.file(new URL('../engine/crabmesh_web_bg.wasm', import.meta.url)).arrayBuffer() });
});

describe('StlReader', () => {
  test('gives the same GLB however the file is cut up', async () => {
    const bytes = await bytesOf(SAMPLES.gear.make());
    const convert = (piece: number) => {
      const reader = new StlReader(true);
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
      const reader = new StlReader(simplify);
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
    const reader = new StlReader(true);
    reader.push(new TextEncoder().encode('junk'));
    expect(() => reader.finish(false)).toThrow('not an STL file');
  });
});

describe('Model', () => {
  test('reads OBJ with its materials, and can turn it upright', () => {
    const flat = new Model(OBJ, 'part.OBJ', MTL, false, true);
    expect([...flat.size]).toEqual([1, 2, 0]);
    expect(new TextDecoder().decode(flat.toGlb(false))).toContain('"name":"red"');
    flat.free();

    const turned = new Model(OBJ, 'part.obj', undefined, true, true);
    expect([...turned.size]).toEqual([1, 0, 2]);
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
    const reader = new StlReader(true);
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

  test('refuses other formats', () => {
    expect(() => new Model(OBJ, 'part.step', undefined, false, true)).toThrow("unsupported format 'step'");
  });
});

describe('sample models', () => {
  test.each(Object.entries(SAMPLES))('%s is closed, with every edge shared by two triangles', async (_, sample) => {
    const bytes = await bytesOf(sample.make());
    const view = new DataView(bytes.buffer);
    const count = view.getUint32(80, true);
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
});
