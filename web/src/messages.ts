/** How the model is drawn. Only pictures change, not the GLB. */
export interface Look {
  style: string;
  color: string;
  smooth: boolean;
}

/** What the page asks of the worker. */
export type Request =
  | { type: 'open'; job: number; name: string; file: Blob; mtl?: Blob; images?: File[]; zUp?: boolean; simplify: boolean }
  | { type: 'look'; look: Look }
  | { type: 'draw'; width: number; height: number; orbit: string; samples: number }
  | { type: 'glb' }
  | { type: 'png' | 'sheet' | 'turntable'; width: number; height: number; orbit: string };

export interface Converted {
  name: string;
  size: number[];
  /** Only when the file tells. */
  unit?: string;
  /** Not for a beam lattice, whose rods overlap. */
  area?: number;
  /** Only a watertight model has one, and not a beam lattice. */
  volume?: number;
  watertight: boolean;
  /** Whether the colour in `Look` makes a difference. */
  takesColor: boolean;
  sourceTriangles: number;
  triangles: number;
  sourceBytes: number;
  glbBytes: number;
  memory: number;
  milliseconds: number;
}

/** What the worker answers. */
export type Response =
  | { type: 'opened'; job: number; result: Converted }
  | { type: 'failed'; job: number; message: string }
  | { type: 'frame'; pixels: Uint8ClampedArray<ArrayBuffer>; width: number; height: number }
  | { type: 'file'; bytes: Uint8Array<ArrayBuffer>; extension: string; mime: string };
