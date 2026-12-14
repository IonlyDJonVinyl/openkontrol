import { forwardRef, useImperativeHandle, useLayoutEffect, useRef } from "react";

export type Point = { x: number; y: number };
export type Viewport = Point & { scale: number };
export type Cable = { index: number; from: Point; to: Point; preview?: boolean; muted?: boolean; color?: string };

function path({ from, to }: Cable) {
  const pull = Math.max(45, Math.abs(to.x - from.x) / 2, Math.abs(to.y - from.y) / 4);
  return new Path2D(`M ${from.x} ${from.y} C ${from.x + pull} ${from.y} ${to.x - pull} ${to.y} ${to.x} ${to.y}`);
}

export function cableAt(canvas: HTMLCanvasElement, cables: Cable[], point: Point) {
  const context = canvas.getContext("2d");
  if (!context) return undefined;
  context.save();
  const ratio = window.devicePixelRatio || 1;
  context.lineWidth = 12 * ratio / context.getTransform().a;
  const hit = [...cables].reverse().find((cable) => !cable.preview && context.isPointInStroke(path(cable), point.x * ratio, point.y * ratio));
  context.restore();
  return hit?.index;
}

export const GraphWireLayer = forwardRef<HTMLCanvasElement, {
  cables: Cable[];
  view: Viewport;
  size: Point;
}>(function GraphWireLayer({ cables, view, size }, ref) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useImperativeHandle(ref, () => canvas.current!, []);

  useLayoutEffect(() => {
    const ratio = window.devicePixelRatio || 1;
    const element = canvas.current!;
    const width = Math.ceil(size.x * ratio);
    const height = Math.ceil(size.y * ratio);
    if (element.width !== width) element.width = width;
    if (element.height !== height) element.height = height;
    const context = element.getContext("2d");
    if (!context) return;
    context.resetTransform();
    context.clearRect(0, 0, width, height);
    context.setTransform(ratio * view.scale, 0, 0, ratio * view.scale, view.x * ratio, view.y * ratio);
    context.lineWidth = 2 / view.scale;
    context.lineCap = "round";
    for (const cable of cables) {
      context.strokeStyle = cable.color ?? (cable.muted ? "#63809a" : cable.preview ? "#8ed8ff" : "#82b8ff");
      context.setLineDash(cable.preview ? [6 / view.scale, 4 / view.scale] : []);
      context.stroke(path(cable));
    }
    context.setLineDash([]);
  }, [cables, size, view]);

  return <canvas ref={canvas} className="pointer-events-none absolute inset-0" aria-hidden
    style={{ width: size.x, height: size.y }} />;
});

