import type { Request } from './messages';

const START = { theta: 30, phi: 65, zoom: 105 };
/** Keeps a large, dense screen from taking seconds to draw. */
const MOST_PIXELS = 1_500_000;

/** Turns and zooms the model. The drawing itself happens in the worker. */
export class View {
  private camera = { ...START };
  private drawing = false;
  private stale = false;
  private settling = 0;
  private held = false;
  private readonly context: CanvasRenderingContext2D;

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly send: (request: Request) => void,
    private readonly onTurned: (orbit: string) => void,
  ) {
    this.context = canvas.getContext('2d')!;

    canvas.addEventListener('pointerdown', (event) => {
      canvas.setPointerCapture(event.pointerId);
      this.held = true;
      clearTimeout(this.settling);
    });
    // Also comes when the browser takes the pointer away.
    canvas.addEventListener('lostpointercapture', () => {
      this.held = false;
      this.draw(true);
    });
    canvas.addEventListener('pointermove', (event) => {
      if (canvas.hasPointerCapture(event.pointerId)) this.turn(-event.movementX * 0.4, -event.movementY * 0.4);
    });
    canvas.addEventListener(
      'wheel',
      (event) => {
        event.preventDefault();
        this.zoom(Math.exp(event.deltaY * 0.001));
      },
      { passive: false },
    );
    canvas.addEventListener('keydown', (event) => {
      const actions: Record<string, () => void> = {
        ArrowLeft: () => this.turn(-10, 0),
        ArrowRight: () => this.turn(10, 0),
        ArrowUp: () => this.turn(0, -10),
        ArrowDown: () => this.turn(0, 10),
        '+': () => this.zoom(0.9),
        '=': () => this.zoom(0.9),
        '-': () => this.zoom(1.1),
      };
      if (event.metaKey || event.ctrlKey || !actions[event.key]) return;

      event.preventDefault();
      actions[event.key]();
    });
    new ResizeObserver(() => this.draw()).observe(canvas);
  }

  /** The camera as model-viewer writes it. */
  get orbit(): string {
    const { theta, phi, zoom } = this.camera;
    return `${Math.round(theta)}deg ${Math.round(phi)}deg ${Math.round(zoom)}%`;
  }

  reset(): void {
    this.camera = { ...START };
    this.draw();
  }

  /**
   * Draws a quick version now, and a fine one when the camera has been still for a moment. Never a fine one
   * while the model is held: it takes long enough to be felt when the drag goes on.
   */
  draw(fine = false): void {
    this.onTurned(this.orbit);
    clearTimeout(this.settling);
    if (!fine && !this.held) this.settling = window.setTimeout(() => this.draw(true), 150);

    // One picture at a time, or they would queue up behind a fast drag.
    if (this.drawing) {
      this.stale = true;
      return;
    }

    const { clientWidth, clientHeight } = this.canvas;
    if (!clientWidth || !clientHeight) return;

    const dense = Math.min(devicePixelRatio, Math.sqrt(MOST_PIXELS / (clientWidth * clientHeight)));
    const scale = fine ? dense : Math.min(0.75, dense);
    const [width, height] = [clientWidth, clientHeight].map((length) => Math.max(1, Math.round(length * scale)));
    this.drawing = true;
    this.send({ type: 'draw', width, height, orbit: this.orbit, samples: fine ? 2 : 1 });
  }

  show(pixels: Uint8ClampedArray<ArrayBuffer>, width: number, height: number): void {
    // Setting the size also clears the canvas; the page's style stretches it to fit.
    this.canvas.width = width;
    this.canvas.height = height;
    this.context.putImageData(new ImageData(pixels, width, height), 0, 0);
    this.ready();
  }

  /** The worker is done with a picture, or has dropped it. */
  ready(): void {
    this.drawing = false;
    if (this.stale) {
      this.stale = false;
      this.draw();
    }
  }

  private turn(theta: number, phi: number): void {
    this.camera.theta = (this.camera.theta + theta) % 360;
    this.camera.phi = Math.min(179, Math.max(1, this.camera.phi + phi));
    this.draw();
  }

  private zoom(factor: number): void {
    this.camera.zoom = Math.min(300, Math.max(35, this.camera.zoom * factor));
    this.draw();
  }
}
