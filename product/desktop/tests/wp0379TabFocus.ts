// Only the tablist's keyboard handler may move focus, and only to its next tab.
export function outsideTabKeyFocus(path: string, text: string) {
  if (!/(^|[\\/])SourcebookPage\.tsx$/.test(path)) return text;
  const start = text.indexOf('role="tablist" aria-label="Sourcebook tabs" onKeyDown={event => {');
  const end = text.indexOf("}}>", start);
  if (start < 0 || end < 0) return text;
  const handler = text.slice(start, end).replace(
    /if \(next === null\) return;\s*event\.preventDefault\(\);\s*buttons\[next\]\.focus\(\);\s*buttons\[next\]\.click\(\);/, "");
  return text.slice(0, start) + handler + text.slice(end);
}

export function outsideCalendarKeyFocus(name: string, text: string) {
  let guarded = outsideTabKeyFocus(name, text);
  if (/(^|[\\/])YearStrip\.tsx$/.test(name)) {
    guarded = guarded.replace("if (!expanded && restore) opener.current?.focus();", "")
      .replace("if (requested && button && (active === document.body || button.closest('[role=grid]')?.contains(active))) button.focus();", "");
  }
  return guarded;
}
