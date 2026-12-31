import './style.css';

import type { Converted, Request, Response } from './messages';
import { SAMPLES } from './samples';
import { View } from './view';

function element<T extends Element>(selector: string): T {
  const found = document.querySelector<T>(selector);
  if (!found) throw new Error(`the page has no ${selector}`);

  return found;
}

const fileInput = element<HTMLInputElement>('#file');
const sampleSelect = element<HTMLSelectElement>('#sample');
const upSelect = element<HTMLSelectElement>('#up');
const simplifyInput = element<HTMLInputElement>('#simplify');
const styleSelect = element<HTMLSelectElement>('#style');
const colorInput = element<HTMLInputElement>('#color');
const smoothInput = element<HTMLInputElement>('#smooth');
const kindSelect = element<HTMLSelectElement>('#picture-kind');
const sizeSelect = element<HTMLSelectElement>('#picture-size');
const downloadButton = element<HTMLButtonElement>('#download');
const captureButton = element<HTMLButtonElement>('#capture');
const status = element<HTMLElement>('#status');

const worker = new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' });
const send = (request: Request) => worker.postMessage(request);

const view = new View(element('#view'), send, (orbit) => {
  element('#orbit').textContent = orbit;
});

let source: { name: string; file: Blob; mtl?: Blob; images?: File[] } | undefined;
let job = 0;

function setState(state: 'busy' | 'ready' | 'failed', text: string): void {
  document.body.dataset.state = state;
  status.textContent = text;
  downloadButton.disabled = captureButton.disabled = state !== 'ready';
  captureButton.textContent = 'Save picture';
}

function convert(): void {
  if (!source) return;

  setState('busy', 'Converting…');
  const zUp = upSelect.value ? upSelect.value === 'z' : undefined;
  send({ type: 'open', job: ++job, ...source, zUp, simplify: simplifyInput.checked });
}

function showLook(): void {
  send({
    type: 'look',
    look: { style: styleSelect.value, color: colorInput.value, smooth: smoothInput.checked },
  });
  view.draw();
}

function openFiles(files: File[]): void {
  const model = files.find((file) => /\.(stl|obj|3mf|glb)$/i.test(file.name));
  if (!model) {
    if (files.length) setState('failed', 'Choose an STL, OBJ, 3MF or GLB file.');
    return;
  }

  sampleSelect.value = '';
  source = {
    name: model.name,
    file: model,
    mtl: files.find((file) => /\.mtl$/i.test(file.name)),
    images: files.filter((file) => /\.(png|jpe?g)$/i.test(file.name)),
  };
  convert();
}

function openSample(): void {
  const sample = SAMPLES[sampleSelect.value];
  if (!sample) return;

  source = { name: sample.name, file: sample.make() };
  convert();
}

worker.onmessage = ({ data }: MessageEvent<Response>) => {
  if (data.type === 'frame') {
    view.show(data.pixels, data.width, data.height);
  } else if (data.type === 'file') {
    save(new Blob([data.bytes], { type: data.mime }), data.extension);
    captureButton.disabled = document.body.dataset.state !== 'ready';
    captureButton.textContent = 'Save picture';
  } else if (data.type === 'failed') {
    view.ready();
    if (data.job === job) setState('failed', `Could not convert this: ${data.message}.`);
  } else if (data.job === job) {
    // Something else may have been chosen since; only the latest counts.
    showFacts(data.result);
    view.ready();
    view.draw(true);
  }
};

worker.onerror = () => setState('failed', 'The converter could not start in this browser.');

function save(blob: Blob, extension: string): void {
  const link = document.createElement('a');
  link.href = URL.createObjectURL(blob);
  link.download = `${source?.name.replace(/\.\w+$/, '') ?? 'model'}.${extension}`;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
}

function showFacts(result: Converted): void {
  const number = new Intl.NumberFormat('en');
  const bytes = (count: number) =>
    count < 1e6 ? `${number.format(Math.ceil(count / 1000))} kB` : `${(count / 1e6).toFixed(1)} MB`;
  const change = (from: string, to: string) => (from === to ? to : `${from} → ${to}`);
  const measure = new Intl.NumberFormat('en', { maximumSignificantDigits: 4 });
  const unit = result.unit ?? 'units';
  const facts: Record<string, string> = {
    '#name': result.name,
    '#size': result.size.map((length) => length.toFixed(1)).join(' × ') + (result.unit ? ` ${result.unit}` : ''),
    // STL and OBJ files don't say which unit they use.
    '#volume': result.volume === undefined ? '–' : `${measure.format(result.volume)} ${unit}³`,
    '#area': result.area === undefined ? '–' : `${measure.format(result.area)} ${unit}²`,
    '#watertight': result.watertight ? 'Yes' : 'No',
    '#triangles': change(number.format(result.sourceTriangles), number.format(result.triangles)),
    '#bytes': change(bytes(result.sourceBytes), bytes(result.glbBytes)),
    '#memory': bytes(result.memory),
  };

  for (const [selector, text] of Object.entries(facts)) {
    element(selector).textContent = text;
  }

  colorInput.disabled = !result.takesColor;
  colorInput.title = result.takesColor ? 'For models without colours of their own' : 'This model has its own colours';
  setState('ready', `Converted in ${number.format(Math.max(1, Math.round(result.milliseconds)))} ms, on this computer.`);
}

fileInput.addEventListener('change', () => {
  openFiles([...(fileInput.files ?? [])]);

  // So that choosing the same file again, after changing it, is noticed.
  fileInput.value = '';
});
sampleSelect.addEventListener('change', openSample);
upSelect.addEventListener('change', convert);
simplifyInput.addEventListener('change', convert);
styleSelect.addEventListener('change', showLook);
colorInput.addEventListener('input', showLook);
smoothInput.addEventListener('change', showLook);
element('#reset').addEventListener('click', () => view.reset());
downloadButton.addEventListener('click', () => send({ type: 'glb' }));
captureButton.addEventListener('click', () => {
  const [width, height] = sizeSelect.value.split('x').map(Number);
  // A turntable takes a few seconds.
  captureButton.disabled = true;
  captureButton.textContent = 'Drawing…';
  send({ type: kindSelect.value as 'png' | 'sheet' | 'turntable', width, height, orbit: view.orbit });
});

const hasFiles = (event: DragEvent) => event.dataTransfer?.types.includes('Files') ?? false;

addEventListener('dragover', (event) => {
  if (!hasFiles(event)) return;

  event.preventDefault();
  document.body.classList.add('dropping');
});

addEventListener('dragleave', (event) => {
  if (!event.relatedTarget) document.body.classList.remove('dropping');
});

addEventListener('drop', (event) => {
  if (!hasFiles(event)) return;

  event.preventDefault();
  document.body.classList.remove('dropping');
  openFiles([...(event.dataTransfer?.files ?? [])]);
});

// The browser may have kept these from an earlier visit.
showLook();
openSample();
