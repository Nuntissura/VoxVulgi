export type AgentUiAuditRequest = {
  limit?: number;
  include_offscreen?: boolean;
};

export type AgentUiActionRequest = {
  audit_id?: string;
  action?: "click" | "scroll_into_view" | "scroll_content" | "scroll_surface" | "activate_product_action" | "set_value" | "select_option";
  scroll_top?: number;
  value?: string;
  actor_id?: string;
  expected_product_action_id?: string;
};

export type AgentUiEffectClass = "read_only" | "external_probe" | "reversible_state_change";

export type AgentUiSelectChoice = {
  value: string;
  label: string;
};

type AgentUiRect = {
  x: number;
  y: number;
  width: number;
  height: number;
};

export type AgentUiElement = {
  audit_id: string;
  id: string | null;
  test_id: string | null;
  tag: string;
  role: string;
  name: string;
  text_preview: string;
  class_name: string;
  type: string | null;
  rendered: boolean;
  in_viewport: boolean;
  disabled: boolean;
  checked: boolean | null;
  selected: boolean | null;
  expanded: boolean | null;
  value_summary: string | null;
  product_action_id: string | null;
  effect_class: AgentUiEffectClass | null;
  input_kind: "text" | "select" | null;
  available_choices: AgentUiSelectChoice[] | null;
  available_choices_truncated: boolean;
  rect: AgentUiRect;
  scroll?: { top: number; height: number; client_height: number; total_count: number | null; rendered_count: number | null };
  collection_position?: { position: number; total: number; item_key: string | null; collection_label: string | null };
  safe_actions: string[];
  dom_path: string;
};

export type AgentUiAuditResult = {
  timestamp_ms: number;
  viewport: { width: number; height: number };
  content_scroll: { top: number; height: number; client_height: number } | null;
  total_candidates: number;
  returned_elements: number;
  truncated: boolean;
  missing_accessible_name_count: number;
  elements: AgentUiElement[];
};

let nextAuditId = 1;

export function normalizeAgentActorId(value: string | undefined, required: boolean): string {
  const actorId = value?.trim() ?? "";
  if (!actorId) {
    if (required) throw new Error("actor_id is required for product actions");
    return "agent";
  }
  if (!/^[a-zA-Z0-9][a-zA-Z0-9._:-]{0,63}$/.test(actorId)) {
    throw new Error("actor_id must be a stable 1-64 character token");
  }
  return actorId;
}

export function requireExpectedProductActionId(
  expectedValue: string | undefined,
  actualValue: string | null,
): string {
  const expected = expectedValue?.trim() ?? "";
  if (!expected) throw new Error("expected_product_action_id is required for product actions");
  if (!/^[a-z0-9][a-z0-9._-]{2,127}$/.test(expected) || expected !== actualValue) {
    throw new Error("expected_product_action_id does not match the current audited control");
  }
  return expected;
}

/** Text that JSON readers accept: a lone surrogate half (for example half of an emoji) becomes U+FFFD. */
export function wellFormedText(value: string): string {
  return value.replace(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g, "�");
}

/** A shortened text never cuts a character in half: the receiving side refuses a lone surrogate. */
function compactText(value: string | null | undefined, maxLength: number): string {
  const compact = wellFormedText((value ?? "").replace(/\s+/g, " ").trim());
  const characters = Array.from(compact);
  return characters.length > maxLength ? `${characters.slice(0, maxLength).join("")}…` : compact;
}

/** Every text of an audit or action receipt made acceptable to the receiving JSON reader. */
export function wellFormedPayload<T>(value: T): T {
  if (typeof value === "string") return wellFormedText(value) as T;
  if (Array.isArray(value)) return value.map((item) => wellFormedPayload(item)) as T;
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [wellFormedText(key), wellFormedPayload(item)])) as T;
  }
  return value;
}

function referencedText(element: HTMLElement, attribute: string): string {
  const ids = (element.getAttribute(attribute) ?? "").split(/\s+/).filter(Boolean);
  return compactText(
    ids
      .map((id) => document.getElementById(id)?.textContent ?? "")
      .filter(Boolean)
      .join(" "),
    240,
  );
}

function implicitRole(element: HTMLElement): string {
  const tag = element.tagName.toLowerCase();
  if (tag === "button" || tag === "summary") return "button";
  if (tag === "a" && element.hasAttribute("href")) return "link";
  if (tag === "select") return element.hasAttribute("multiple") ? "listbox" : "combobox";
  if (tag === "textarea") return "textbox";
  if (tag === "input") {
    const type = (element.getAttribute("type") ?? "text").toLowerCase();
    if (type === "checkbox") return "checkbox";
    if (type === "radio") return "radio";
    if (type === "search") return "searchbox";
    if (type === "range") return "slider";
    if (type === "number") return "spinbutton";
    if (type === "button" || type === "submit" || type === "reset") return "button";
    return "textbox";
  }
  if (/^h[1-6]$/.test(tag)) return "heading";
  if (tag === "nav") return "navigation";
  if (tag === "form") return "form";
  if (tag === "table") return "table";
  if (tag === "details") return "group";
  if (tag === "section") return "region";
  return "generic";
}

function accessibleName(element: HTMLElement, role: string): string {
  const ariaLabel = compactText(element.getAttribute("aria-label"), 240);
  if (ariaLabel) return ariaLabel;
  const labelledBy = referencedText(element, "aria-labelledby");
  if (labelledBy) return labelledBy;
  if (
    element instanceof HTMLInputElement ||
    element instanceof HTMLSelectElement ||
    element instanceof HTMLTextAreaElement
  ) {
    const labelText = compactText(
      Array.from(element.labels ?? [])
        .map((label) => label.textContent ?? "")
        .join(" "),
      240,
    );
    if (labelText) return labelText;
    const placeholder = compactText(element.getAttribute("placeholder"), 240);
    if (placeholder) return placeholder;
  }
  if (
    role === "button" ||
    role === "link" ||
    role === "heading" ||
    role === "tab" ||
    role === "option" ||
    element.tagName.toLowerCase() === "summary"
  ) {
    const contentName = compactText(element.textContent, 240);
    if (contentName) return contentName;
  }
  const title = compactText(element.getAttribute("title"), 240);
  if (title) return title;
  return "";
}

function isRendered(element: HTMLElement): boolean {
  const style = window.getComputedStyle(element);
  return (
    style.display !== "none" &&
    style.visibility !== "hidden" &&
    style.opacity !== "0" &&
    element.getClientRects().length > 0
  );
}

function auditIdFor(element: HTMLElement): string {
  const current = element.dataset.vvAgentAuditId?.trim();
  if (current) return current;
  const assigned = `vv-audit-${nextAuditId++}`;
  element.dataset.vvAgentAuditId = assigned;
  return assigned;
}

function stateBoolean(element: HTMLElement, attribute: string): boolean | null {
  const value = element.getAttribute(attribute);
  if (value === null) return null;
  return value === "true";
}

function domPath(element: HTMLElement): string {
  const parts: string[] = [];
  let current: HTMLElement | null = element;
  while (current && parts.length < 5) {
    let part = current.tagName.toLowerCase();
    if (current.id) {
      part += `#${current.id}`;
      parts.unshift(part);
      break;
    }
    const testId = current.dataset.testid;
    if (testId) part += `[data-testid="${testId}"]`;
    else if (current.parentElement) {
      const siblings = Array.from(current.parentElement.children).filter(
        (candidate) => candidate.tagName === current?.tagName,
      );
      if (siblings.length > 1) part += `:nth-of-type(${siblings.indexOf(current) + 1})`;
    }
    parts.unshift(part);
    current = current.parentElement;
  }
  return parts.join(" > ");
}

function safeValueSummary(element: HTMLElement): string | null {
  if (element instanceof HTMLSelectElement) {
    return compactText(element.selectedOptions.item(0)?.textContent ?? "", 120);
  }
  if (element instanceof HTMLInputElement) {
    const type = (element.type || "text").toLowerCase();
    if (type === "checkbox" || type === "radio") return element.checked ? "checked" : "not_checked";
    const sensitive = `${element.id} ${element.name} ${element.getAttribute("aria-label") ?? ""}`.toLowerCase();
    if (type === "password" || /cookie|token|password|secret/.test(sensitive)) return "<redacted>";
    return element.value ? `${element.value.length} characters` : "empty";
  }
  if (element instanceof HTMLTextAreaElement) {
    return element.value ? `${element.value.length} characters` : "empty";
  }
  return null;
}

function isSensitiveAgentInput(element: HTMLElement): boolean {
  const descriptor = `${element.id} ${(element as HTMLInputElement).name ?? ""} ${element.getAttribute("aria-label") ?? ""} ${element.getAttribute("placeholder") ?? ""}`.toLowerCase();
  return (element instanceof HTMLInputElement && element.type.toLowerCase() === "password") ||
    /cookie|token|password|secret|credential/.test(descriptor);
}

export function classifySafeAgentActions(
  tag: string,
  role: string,
  hasStructuralState: boolean,
  explicitlySafe: boolean,
  productActionId = "",
  effectClass = "",
  inputKind = "",
  scrollSurface = false,
): string[] {
  const actions = ["scroll_into_view"];
  if (scrollSurface) actions.push("scroll_surface");
  if (tag === "summary" || role === "tab" || hasStructuralState || explicitlySafe) actions.push("click");
  if (
    /^[a-z0-9][a-z0-9._-]{2,127}$/.test(productActionId) &&
    ["read_only", "external_probe", "reversible_state_change"].includes(effectClass)
  ) {
    if (inputKind === "select" && tag === "select") actions.push("select_option");
    else if (inputKind === "text" && (tag === "input" || tag === "textarea")) actions.push("set_value");
    else actions.push("activate_product_action");
  }
  return actions;
}

function describeElement(element: HTMLElement): AgentUiElement {
  const rect = element.getBoundingClientRect();
  const tag = element.tagName.toLowerCase();
  const role = element.getAttribute("role")?.trim() || implicitRole(element);
  const rendered = isRendered(element);
  const inViewport =
    rendered &&
    rect.bottom > 0 &&
    rect.right > 0 &&
    rect.top < window.innerHeight &&
    rect.left < window.innerWidth;
  const ariaChecked = stateBoolean(element, "aria-checked");
  const ariaSelected = stateBoolean(element, "aria-selected");
  const nativeChecked =
    element instanceof HTMLInputElement && (element.type === "checkbox" || element.type === "radio")
      ? element.checked
      : null;
  const productActionId = element.dataset.agentActionId?.trim() ?? "";
  const rawEffectClass = element.dataset.agentEffectClass?.trim() ?? "";
  const effectClass = ["read_only", "external_probe", "reversible_state_change"].includes(rawEffectClass)
    ? rawEffectClass as AgentUiEffectClass
    : null;
  const declaredInputKind = element.dataset.agentInputKind?.trim() ?? "";
  const inputKind = !isSensitiveAgentInput(element) &&
    ((declaredInputKind === "select" && element instanceof HTMLSelectElement) ||
      (declaredInputKind === "text" &&
        (element instanceof HTMLTextAreaElement || element instanceof HTMLInputElement)))
    ? declaredInputKind as "text" | "select"
    : null;
  const enabledSelectOptions = inputKind === "select" && element instanceof HTMLSelectElement
    ? Array.from(element.options).filter((option) => !option.disabled)
    : [];
  const availableChoices = enabledSelectOptions
    .filter((option) => option.value.length <= 512)
    .slice(0, 100)
    .map((option) => ({
      value: option.value,
      label: compactText(option.textContent || option.label || option.value, 120),
    }));
  return {
    audit_id: auditIdFor(element),
    id: element.id || null,
    test_id: element.dataset.testid || null,
    tag,
    role,
    name: accessibleName(element, role),
    text_preview: compactText(element.textContent, 180),
    class_name: compactText(element.className, 180),
    type: element.getAttribute("type"),
    rendered,
    in_viewport: inViewport,
    disabled:
      (element instanceof HTMLButtonElement ||
        element instanceof HTMLInputElement ||
        element instanceof HTMLSelectElement ||
        element instanceof HTMLTextAreaElement) &&
      element.disabled,
    checked: ariaChecked ?? nativeChecked,
    selected: ariaSelected ?? stateBoolean(element, "aria-pressed"),
    expanded:
      stateBoolean(element, "aria-expanded") ??
      (element instanceof HTMLDetailsElement ? element.open : null),
    value_summary: safeValueSummary(element),
    product_action_id: productActionId || null,
    effect_class: effectClass,
    input_kind: inputKind,
    available_choices: inputKind === "select" ? availableChoices : null,
    available_choices_truncated:
      inputKind === "select" && availableChoices.length < enabledSelectOptions.length,
    rect: {
      x: Math.round(rect.x),
      y: Math.round(rect.y),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
    },
    ...(element.dataset.agentScrollRegion === "true" ? { scroll: {
      top: Math.round(element.scrollTop),
      height: Math.round(element.scrollHeight),
      client_height: Math.round(element.clientHeight),
      total_count: element.dataset.totalCount === undefined ? null : Number(element.dataset.totalCount),
      rendered_count: element.dataset.renderedCount === undefined ? null : Number(element.dataset.renderedCount),
    } } : {}),
    ...(element.hasAttribute("aria-posinset") && element.hasAttribute("aria-setsize") ? { collection_position: {
      position: Number(element.getAttribute("aria-posinset")),
      total: Number(element.getAttribute("aria-setsize")),
      item_key: element.dataset.collectionKey ?? null,
      collection_label: element.closest('[data-agent-scroll-region="true"]')?.getAttribute("aria-label") ?? null,
    } } : {}),
    safe_actions: classifySafeAgentActions(
      tag,
      role,
      element.hasAttribute("aria-pressed") ||
        element.hasAttribute("aria-expanded") ||
        (role === "option" && element.hasAttribute("aria-selected")),
      element.dataset.agentSafeAction === "true",
      productActionId,
      rawEffectClass,
      inputKind ?? "",
      element.dataset.agentScrollRegion === "true",
    ),
    dom_path: domPath(element),
  };
}

export function buildAgentUiAudit(request: AgentUiAuditRequest = {}): AgentUiAuditResult {
  // WP-0212: app chrome is part of the product surface too. Restricting the
  // inventory to `.content` made the mandated headless proof path unable to
  // inspect stateful topbar controls such as the Safe Mode pill. Action safety
  // remains governed by classifySafeAgentActions; widening discovery does not
  // make generic chrome buttons clickable.
  const root = document.body;
  const requestedLimit = Number.isFinite(request.limit) ? Number(request.limit) : 700;
  const limit = Math.max(1, Math.min(1500, Math.trunc(requestedLimit)));
  const candidates = Array.from(
    root.querySelectorAll<HTMLElement>(
      [
        "h1",
        "h2",
        "h3",
        "nav",
        "form",
        "section",
        "table",
        "details",
        "summary",
        "button",
        "a[href]",
        "input",
        "select",
        "textarea",
        "[role]",
        "[data-testid]",
      ].join(","),
    ),
  );
  const unique = Array.from(new Set(candidates));
  const described = unique.map(describeElement);
  const eligible = request.include_offscreen === false
    ? described.filter((element) => element.in_viewport)
    : described.filter((element) => element.rendered);
  const elements = eligible.slice(0, limit);
  const content = document.querySelector<HTMLElement>(".content");
  return {
    timestamp_ms: Date.now(),
    viewport: { width: window.innerWidth, height: window.innerHeight },
    content_scroll: content
      ? {
          top: Math.round(content.scrollTop),
          height: Math.round(content.scrollHeight),
          client_height: Math.round(content.clientHeight),
        }
      : null,
    total_candidates: eligible.length,
    returned_elements: elements.length,
    truncated: eligible.length > elements.length,
    missing_accessible_name_count: elements.filter(
      (element) =>
        ["button", "link", "textbox", "searchbox", "combobox", "checkbox", "radio", "tab", "option"].includes(
          element.role,
        ) && !element.name,
    ).length,
    elements,
  };
}

export function performAgentUiAction(request: AgentUiActionRequest): Record<string, unknown> {
  const action = request.action;
  if (action === "scroll_content") {
    const content = document.querySelector<HTMLElement>(".content");
    if (!content) throw new Error("content scroll surface is unavailable");
    const requested = Number(request.scroll_top ?? 0);
    content.scrollTop = Math.max(0, Math.min(content.scrollHeight, Number.isFinite(requested) ? requested : 0));
    return {
      action,
      actor_id: normalizeAgentActorId(request.actor_id, false),
      scroll_top: Math.round(content.scrollTop),
    };
  }

  const auditId = request.audit_id?.trim();
  if (!auditId) throw new Error("audit_id is required");
  const target = document.querySelector<HTMLElement>(`[data-vv-agent-audit-id="${CSS.escape(auditId)}"]`);
  if (!target) throw new Error(`audit element not found: ${auditId}; run ui_audit again`);
  const before = describeElement(target);

  if (action === "scroll_into_view") {
    target.scrollIntoView({ behavior: "auto", block: "center", inline: "nearest" });
  } else if (action === "scroll_surface") {
    if (!before.safe_actions.includes("scroll_surface")) throw new Error("refused undeclared scroll surface");
    const actorId = normalizeAgentActorId(request.actor_id, true);
    const requested = Number(request.scroll_top ?? 0);
    if (!Number.isFinite(requested)) throw new Error("scroll_top must be finite");
    target.scrollTop = Math.max(0, Math.min(target.scrollHeight - target.clientHeight, requested));
    return { action, actor_id: actorId, target_before: before, scroll_top: Math.round(target.scrollTop) };
  } else if (action === "click") {
    if (!before.safe_actions.includes("click")) {
      throw new Error(`refused unsafe click for ${before.tag} "${before.name || before.text_preview}"`);
    }
    if (before.disabled) throw new Error(`refused disabled control: ${before.name || before.audit_id}`);
    target.click();
  } else if (action === "activate_product_action") {
    if (!before.safe_actions.includes("activate_product_action")) {
      throw new Error(`refused undeclared product action for ${before.tag} "${before.name || before.text_preview}"`);
    }
    if (!before.product_action_id || !before.effect_class) {
      throw new Error("refused product action without stable ID and allowed effect classification");
    }
    requireExpectedProductActionId(request.expected_product_action_id, before.product_action_id);
    const actorId = normalizeAgentActorId(request.actor_id, true);
    if (before.disabled) throw new Error(`refused disabled control: ${before.name || before.audit_id}`);
    target.click();
    return {
      action,
      accepted: true,
      accepted_at_ms: Date.now(),
      actor_id: actorId,
      product_action_id: before.product_action_id,
      effect_class: before.effect_class,
      target_before: before,
    };
  } else if (action === "select_option") {
    if (!before.safe_actions.includes("select_option") || !(target instanceof HTMLSelectElement)) {
      throw new Error("refused select interaction without explicit semantic opt-in");
    }
    requireExpectedProductActionId(request.expected_product_action_id, before.product_action_id);
    if (before.disabled) throw new Error(`refused disabled control: ${before.name || before.audit_id}`);
    const actorId = normalizeAgentActorId(request.actor_id, true);
    const value = request.value;
    if (typeof value !== "string" || value.length > 512) throw new Error("bounded select value is required");
    const option = Array.from(target.options).find((candidate) => candidate.value === value);
    if (!option || option.disabled) throw new Error("refused unavailable select option");
    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set;
    setter?.call(target, value);
    target.dispatchEvent(new Event("change", { bubbles: true }));
    return {
      action,
      accepted: true,
      accepted_at_ms: Date.now(),
      actor_id: actorId,
      product_action_id: before.product_action_id,
      effect_class: before.effect_class,
      value_summary: compactText(option.textContent, 120),
      target_before: before,
    };
  } else if (action === "set_value") {
    if (!before.safe_actions.includes("set_value") ||
      !(target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) ||
      isSensitiveAgentInput(target)) {
      throw new Error("refused text interaction without explicit non-secret semantic opt-in");
    }
    requireExpectedProductActionId(request.expected_product_action_id, before.product_action_id);
    if (before.disabled) throw new Error(`refused disabled control: ${before.name || before.audit_id}`);
    const actorId = normalizeAgentActorId(request.actor_id, true);
    const value = request.value;
    if (typeof value !== "string" || value.length > 2_048) throw new Error("bounded text value is required");
    const prototype = target instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(prototype, "value")?.set;
    setter?.call(target, value);
    target.dispatchEvent(new Event("input", { bubbles: true }));
    target.dispatchEvent(new Event("change", { bubbles: true }));
    return {
      action,
      accepted: true,
      accepted_at_ms: Date.now(),
      actor_id: actorId,
      product_action_id: before.product_action_id,
      effect_class: before.effect_class,
      value_summary: value ? `${value.length} characters` : "empty",
      target_before: before,
    };
  } else {
    throw new Error(`unsupported UI action: ${String(action)}`);
  }

  return {
    action,
    actor_id: normalizeAgentActorId(request.actor_id, false),
    target_before: before,
  };
}
