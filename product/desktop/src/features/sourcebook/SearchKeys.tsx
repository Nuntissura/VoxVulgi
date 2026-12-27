import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";

type Providers = { naver: boolean; brave: boolean };

export function SearchKeys({ installed }: { installed: boolean }) {
  const [open, setOpen] = useState(false);
  return <details onToggle={event => setOpen(event.currentTarget.open)}>
    <summary data-agent-action-id="sb-search-keys" data-agent-effect-class="read_only">Picture search providers</summary>
    {open && <ProviderSettings installed={installed} />}
  </details>;
}

function ProviderSettings({ installed }: { installed: boolean }) {
  const [status, setStatus] = useState<Providers | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    invoke<Providers>("sourcebook_search_keys_status")
      .then(reply => { if (active) setStatus(reply); })
      .catch(() => { if (active) setError("Could not read provider settings. Close this section and reopen it to retry."); });
    return () => { active = false; };
  }, []);

  if (!status) return <p role="status">{error || "Reading provider settings…"}</p>;
  return <>
    <p>{installed
      ? "Agents can search pictures through providers you configure here. Saving a key leaves live access unchanged."
      : "This isolated profile cannot change credentials. Manage search providers in the installed app."}</p>
    {(["naver", "brave"] as const).map(provider => <ProviderRow key={provider} provider={provider}
      installed={installed} configured={status[provider]}
      onSaved={configured => setStatus(current => current && { ...current, [provider]: configured })} />)}
  </>;
}

function ProviderRow({ provider, installed, configured, onSaved }: {
  provider: keyof Providers; installed: boolean; configured: boolean; onSaved: (configured: boolean) => void;
}) {
  const naver = provider === "naver";
  const name = naver ? "Naver" : "Brave";
  const client = useRef<HTMLInputElement>(null);
  const secret = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  async function save(remove: boolean) {
    if (!installed || busy) return;
    const clientId = remove ? null : client.current?.value.trim() || null;
    const key = remove ? null : secret.current?.value.trim() || null;
    if (!remove && (!key || (naver && !clientId))) {
      setMessage(naver ? "Enter the client ID and secret." : "Enter the API key.");
      return;
    }
    setBusy(true);
    setMessage("");
    if (client.current) client.current.value = "";
    if (secret.current) secret.current.value = "";
    try {
      const state = await invoke<Providers>("sourcebook_search_keys_set", { provider, clientId, secret: key });
      onSaved(state[provider]);
      setMessage(remove ? "Removed." : "Saved.");
    } catch {
      setMessage("Could not change this provider. Check the credentials and try again.");
    } finally {
      setBusy(false);
    }
  }
  return <div className="sb-pline">
    <strong>{name} · {configured ? "Configured" : "Off"}</strong>
    {naver && <label>Client ID <input ref={client} type="password" autoComplete="off" disabled={!installed || busy}
      data-agent-action-id="sb-nav-client" data-agent-input-kind="secret" data-agent-effect-class="credential" /></label>}
    <label>{naver ? "Client secret" : "API key"} <input ref={secret} type="password" autoComplete="off" disabled={!installed || busy}
      data-agent-action-id={"sb-" + provider + "-secret"} data-agent-input-kind="secret" data-agent-effect-class="credential" /></label>
    <button type="button" disabled={!installed || busy} onClick={() => void save(false)}
      data-agent-action-id={"sb-" + provider + "-save"} data-agent-effect-class="credential">{configured ? "Replace" : "Save"} {name} key</button>
    {configured && <button type="button" disabled={!installed || busy} onClick={() => void save(true)}
      data-agent-action-id={"sb-" + provider + "-remove"} data-agent-effect-class="credential">Remove {name} key</button>}
    <span role="status">{message}</span>
  </div>;
}
