import { useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { createPortal } from "react-dom";

export type FaceRegion = [x: number, y: number, width: number, height: number];
export type RegionPercent = [left: string, top: string, width: string, height: string];
type Point = [x: number, y: number];

export function usableFaceRegion([x, y, width, height]: FaceRegion): boolean {
  return [x, y, width, height].every(Number.isFinite)
    && x >= 0 && y >= 0 && width > 0 && height > 0
    && Math.fround(x + width) <= 1 && Math.fround(y + height) <= 1;
}

export function readRegionPercent(values: RegionPercent): FaceRegion | null {
  if (!values.every(value => /^(?:\d{1,3}(?:\.\d{1,4})?|\.\d{1,4})$/.test(value.trim()))) return null;
  const [x, y, width, height] = values.map(value => Math.fround(Number(value) / 100));
  const region: FaceRegion = [x, y, width, height];
  return usableFaceRegion(region) ? region : null;
}

export function regionPercent([x, y, width, height]: FaceRegion): RegionPercent {
  const quantize = (value: number) => Math.round(value * 10000);
  const left = quantize(x);
  const top = quantize(y);
  return [String(left / 100), String(top / 100),
    String((quantize(x + width) - left) / 100), String((quantize(y + height) - top) / 100)];
}

export type FaceRegionMark = { id: string; label: string; region: FaceRegion; selected: boolean };
type ImageBounds = { left: number; top: number; width: number; height: number };

function originalBounds(stage: HTMLElement): ImageBounds | null {
  const image = stage.querySelector<HTMLImageElement>("img.media-library-inline-playback");
  if (!image?.naturalWidth || !image.naturalHeight) return null;
  const box = image.getBoundingClientRect();
  const stageBox = stage.getBoundingClientRect();
  const scale = Math.min(box.width / image.naturalWidth, box.height / image.naturalHeight);
  if (!(scale > 0)) return null;
  const width = image.naturalWidth * scale;
  const height = image.naturalHeight * scale;
  return { left: box.left - stageBox.left + (box.width - width) / 2,
    top: box.top - stageBox.top + (box.height - height) / 2, width, height };
}

function between(first: Point, last: Point): FaceRegion {
  return [Math.min(first[0], last[0]), Math.min(first[1], last[1]),
    Math.abs(first[0] - last[0]), Math.abs(first[1] - last[1])];
}

function pointerPosition(event: PointerEvent<HTMLDivElement>): Point {
  const box = event.currentTarget.getBoundingClientRect();
  const pin = (value: number) => Math.min(1, Math.max(0, value));
  return [pin((event.clientX - box.left) / box.width), pin((event.clientY - box.top) / box.height)];
}

function relativeStyle([x, y, width, height]: FaceRegion) {
  return { left: `${100 * x}%`, top: `${100 * y}%`, width: `${100 * width}%`, height: `${100 * height}%` };
}

export function FaceRegions({ stage, marks, draft, onDraw }: {
  stage: HTMLElement | null;
  marks: readonly FaceRegionMark[];
  draft?: FaceRegion | null;
  onDraw?: (region: FaceRegion) => void;
}) {
  const [bounds, setBounds] = useState<ImageBounds | null>(null);
  const [rubberBand, setRubberBand] = useState<FaceRegion | null>(null);
  const origin = useRef<{ id: number; start: Point } | null>(null);
  useLayoutEffect(() => {
    if (!stage) { setBounds(null); return; }
    const measure = () => setBounds(originalBounds(stage));
    const resize = new ResizeObserver(measure);
    resize.observe(stage);
    stage.addEventListener("load", measure, true);
    stage.addEventListener("error", measure, true);
    measure();
    return () => {
      resize.disconnect();
      stage.removeEventListener("load", measure, true);
      stage.removeEventListener("error", measure, true);
    };
  }, [stage]);

  if (!stage || !bounds) return null;
  const drawRegion = rubberBand ?? draft;
  const finish = (event: PointerEvent<HTMLDivElement>, save: boolean) => {
    const current = origin.current;
    if (!current || current.id !== event.pointerId) return;
    origin.current = null;
    setRubberBand(null);
    if (!save) return;
    const region = between(current.start, pointerPosition(event));
    if (usableFaceRegion(region)) onDraw?.(region);
  };
  return createPortal(<div aria-hidden="true" className={onDraw ? "sb-face-regions is-drawing" : "sb-face-regions"} style={bounds}
    onPointerDown={event => {
      if (!onDraw || event.button !== 0 || !event.isPrimary) return;
      const start = pointerPosition(event);
      event.currentTarget.setPointerCapture(event.pointerId);
      origin.current = { id: event.pointerId, start };
      setRubberBand(between(start, start));
    }}
    onPointerMove={event => {
      const current = origin.current;
      if (current?.id === event.pointerId) setRubberBand(between(current.start, pointerPosition(event)));
    }}
    onPointerUp={event => finish(event, true)}
    onPointerCancel={event => finish(event, false)}
    onLostPointerCapture={event => finish(event, false)}>
    {marks.filter(mark => usableFaceRegion(mark.region)).map(mark => <span key={mark.id}
      className={mark.selected ? "sb-face-region is-selected" : "sb-face-region"} style={relativeStyle(mark.region)}><b>{mark.label}</b></span>)}
    {drawRegion ? <span className="sb-face-region is-draft" style={relativeStyle(drawRegion)} /> : null}
  </div>, stage);
}
