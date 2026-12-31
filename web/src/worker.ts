import init, { Model, StlReader } from '../engine/crabmesh_web';

import type { Look, Request, Response } from './messages';

const engine = init();
let model: Model | undefined;
let look: Look = { style: 'solid', color: '#ffffff', smooth: false };

const answer = (message: Response, transfer: Transferable[] = []) => self.postMessage(message, { transfer });
const bytesOf = async (file: Blob) => new Uint8Array(await file.arrayBuffer());

async function read({ name, file, mtl, zUp, simplify }: Request & { type: 'open' }): Promise<Model> {
  if (!/\.stl$/i.test(name)) {
    return new Model(await bytesOf(file), name, mtl && (await bytesOf(mtl)), zUp, simplify);
  }

  // Piece by piece, so that a large file is never in memory as a whole.
  const reader = new StlReader(simplify);
  try {
    const stream = file.stream().getReader();
    for (let piece = await stream.read(); !piece.done; piece = await stream.read()) reader.push(piece.value);
  } catch (error) {
    reader.free();
    throw error;
  }

  return reader.finish(zUp ?? false);
}

async function open(request: Request & { type: 'open' }): Promise<void> {
  model?.free();
  model = undefined;

  const start = performance.now();
  model = await read(request);
  model.setLook(look.style, look.color, look.smooth);
  const glbBytes = model.toGlb(true).length;

  answer({
    type: 'opened',
    job: request.job,
    result: {
      name: request.name,
      size: [...model.size],
      unit: model.unit,
      area: model.area,
      volume: model.volume,
      watertight: model.watertight,
      takesColor: model.takesColor,
      sourceTriangles: model.sourceTriangles,
      triangles: model.triangles,
      sourceBytes: request.file.size,
      glbBytes,
      memory: (await engine).memory.buffer.byteLength,
      milliseconds: performance.now() - start,
    },
  });
}

async function handle(request: Request): Promise<void> {
  await engine;
  if (request.type === 'open') return open(request);
  if (request.type === 'look') look = request.look;
  if (!model) return;

  if (request.type === 'look') {
    model.setLook(look.style, look.color, look.smooth);
  } else if (request.type === 'draw') {
    const { width, height, orbit, samples } = request;
    const pixels = new Uint8ClampedArray(model.toPixels(width, height, orbit, samples).buffer as ArrayBuffer);
    answer({ type: 'frame', pixels, width, height }, [pixels.buffer]);
  } else if (request.type === 'glb') {
    const bytes = model.toGlb(true) as Uint8Array<ArrayBuffer>;
    answer({ type: 'file', bytes, extension: 'glb', mime: 'model/gltf-binary' });
  } else {
    const { type, width, height, orbit } = request;
    const bytes =
      type === 'sheet'
        ? model.toSheet(width, height, 'iso,front,right,top')
        : type === 'turntable'
          ? model.toTurntable(width, height, orbit, 48, 4)
          : model.toPng(width, height, orbit);
    const extension = type === 'png' ? type : `${type}.png`;
    answer({ type: 'file', bytes: bytes as Uint8Array<ArrayBuffer>, extension, mime: 'image/png' });
  }
}

// One request at a time: opening is asynchronous, and nothing may use the model halfway through.
let queue = Promise.resolve();
let job = 0;

self.onmessage = ({ data }: MessageEvent<Request>) => {
  queue = queue.then(async () => {
    if (data.type === 'open') job = data.job;
    try {
      await handle(data);
    } catch (error) {
      answer({ type: 'failed', job, message: (error as Error).message ?? String(error) });
    }
  });
};
