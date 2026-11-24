const DRAG_REGION = '[data-window-drag-region="true"]';
const INTERACTIVE_TARGET = 'button, a, input, textarea, select, option, label, summary, [role="button"], [role="slider"], [role="textbox"], [contenteditable]:not([contenteditable="false"]), [data-no-drag="true"]';

export function canStartWindowChromeDrag(target: Pick<Element, "closest">, button: number, defaultPrevented: boolean): boolean {
  return button === 0 && !defaultPrevented && target.closest(DRAG_REGION) != null && target.closest(INTERACTIVE_TARGET) == null;
}
