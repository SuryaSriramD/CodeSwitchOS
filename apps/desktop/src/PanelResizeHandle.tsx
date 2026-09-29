import { useEffect, useRef, useState, type PointerEvent } from "react";

export function PanelResizeHandle({ label, width, min, max, reverse = false, onResize }: {
  label: string; width: number; min: number; max: number; reverse?: boolean; onResize: (width: number) => void;
}) {
  const handle = useRef<HTMLDivElement>(null);
  const [measuredWidth, setMeasuredWidth] = useState<number | null>(null);
  useEffect(() => {
    const panel = handle.current?.parentElement;
    if (!panel) return;
    const measure = () => {
      const actual = panel.getBoundingClientRect().width;
      setMeasuredWidth(actual > 0 ? Math.round(actual) : null);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(panel);
    return () => observer.disconnect();
  }, [width]);
  const actualWidth = measuredWidth ?? width;
  const start = (event: PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    const element = event.currentTarget, startX = event.clientX;
    const startWidth = element.parentElement?.getBoundingClientRect().width || width;
    element.setPointerCapture(event.pointerId);
    const move = (next: globalThis.PointerEvent) => onResize(Math.max(min, Math.min(max, startWidth + (next.clientX - startX) * (reverse ? -1 : 1))));
    const end = () => { element.removeEventListener("pointermove", move); element.removeEventListener("lostpointercapture", end); };
    element.addEventListener("pointermove", move); element.addEventListener("lostpointercapture", end);
  };
  return <div ref={handle} className="panel-resize-handle" role="separator" tabIndex={0} aria-label={label}
    aria-orientation="vertical" aria-valuemin={min} aria-valuemax={max} aria-valuenow={actualWidth}
    onPointerDown={start} onDoubleClick={() => onResize(reverse ? 420 : 280)}
    onKeyDown={event => {
      if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
      event.preventDefault();
      onResize(event.key === "Home" ? min : event.key === "End" ? max : Math.max(min, Math.min(max,
        actualWidth + (event.key === "ArrowRight" ? 16 : -16) * (reverse ? -1 : 1))));
    }} />;
}
