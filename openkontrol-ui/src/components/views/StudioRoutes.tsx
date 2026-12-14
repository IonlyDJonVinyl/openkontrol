import { useEffect, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/tauri";
import { isDesktop } from "../../lib/api";
import { useStore } from "../../stores/useStore";
import { Button } from "../ui/Button";

type Route = { node: string; protocol: string; target: string; reserve: string | null; primary: string | null; status: string; detail: string | null };
type MasterPolicy = { pinned_deck: number | null; on_air_fallback: boolean; settle_ms: number };
type Snapshot = {
  installed: boolean;
  revision: number;
  restoring: boolean;
  restore_error: string | null;
  can_retry_restore: boolean;
  can_rollback: boolean;
  master: { selected: number | null; candidate: number | null; policy: MasterPolicy };
  error: string | null;
  routes: Route[];
  ltc_defaults: { device: string | null; rate: string } | null;
  legacy_ltc: { device: string | null; frame_rate: string | null; running: boolean; signal_active: boolean; native_deck: number | null; simulator_deck: number | null } | null;
};

type Props = {
  onLoadInstalled: () => void;
  draftMatches: boolean;
  onMigrateLtc: (route: { deck: number; device: string; rate: string; native: boolean }) => void;
  onOpen: () => void;
  onReadSaved: () => void;
};

export function StudioRoutes({ onLoadInstalled, draftMatches, onMigrateLtc, onOpen, onReadSaved }: Props) {
  const show = useStore((state) => state.show);
  const setShow = useStore((state) => state.setShow);
  const [armError, setArmError] = useState("");
  const [recoveryBusy, setRecoveryBusy] = useState(false);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [readError, setReadError] = useState("");
  const [action, setAction] = useState<{ primary: string; message: string; busy: boolean } | null>(null);

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    let timer: number;
    async function refresh() {
      try {
        const next = await invoke<Snapshot>("studio_routes");
        if (active) { setSnapshot(next); setReadError(""); }
      } catch (error) {
        if (active) setReadError(String(error));
      } finally {
        if (active) timer = window.setTimeout(refresh, 500);
      }
    }
    void refresh();
    return () => { active = false; window.clearTimeout(timer); };
  }, []);

  async function verifyPair(primary: string, reserve: boolean) {
    setAction({ primary, message: "Verifying the primary and reserve…", busy: true });
    try {
      const receiver = await invoke<string>(reserve ? "osc_switch_to_reserve" : "osc_verify_pair_primary", { primary });
      setAction({ primary, message: `${reserve ? "Reserve" : "Primary"} selected at ${receiver}. The show remains disarmed.`, busy: false });
    } catch (error) {
      setAction({ primary, message: String(error), busy: false });
    }
  }

  const disarmed = !!show?.required && !show.armed && !show.handover;

  async function changeArming(armed: boolean) {
    if (armed && !window.confirm("Arm the show and allow configured outputs?")) return;
    setArmError("");
    try { setShow(await invoke("show_arm", { armed })); }
    catch (error) { setArmError(String(error)); }
  }

  async function recover(command: "studio_retry_restore" | "studio_rollback") {
    if (!snapshot || !disarmed || recoveryBusy) return;
    if (command === "studio_rollback" && !window.confirm("Install the previous deployment? The show stays disarmed.")) return;
    setRecoveryBusy(true);
    setArmError("");
    try {
      await invoke(command, { generation: snapshot.revision });
      setSnapshot(await invoke<Snapshot>("studio_routes"));
    } catch (error) { setArmError(String(error)); }
    finally { setRecoveryBusy(false); }
  }

  async function setMaster(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!snapshot || !disarmed || recoveryBusy) return;
    const values = new FormData(event.currentTarget);
    const deck = String(values.get("pinned") ?? "");
    setRecoveryBusy(true);
    setArmError("");
    try {
      await invoke("studio_master_policy", { generation: snapshot.revision, policy: {
        pinned_deck: deck ? Number(deck) : null,
        on_air_fallback: values.has("fallback"),
        settle_ms: Number(values.get("settle")),
      } });
      setSnapshot(await invoke<Snapshot>("studio_routes"));
    } catch (error) { setArmError(String(error)); }
    finally { setRecoveryBusy(false); }
  }

  const ltc = snapshot?.legacy_ltc;
  const ltcDeck = ltc?.native_deck ?? ltc?.simulator_deck;
  const defaultAudio = ltc?.device ?? snapshot?.ltc_defaults?.device;
  const defaultRate = ltc?.frame_rate ?? snapshot?.ltc_defaults?.rate;
  async function stopLegacyLtc() {
    setArmError("");
    try { await invoke("smpte_stop"); }
    catch (error) { setArmError(String(error)); }
  }
  function reserveControls(primary: string, reserve: string, selected: string | null) {
    return <>
      <p>Approved reserve {reserve}</p>
      {!selected && <p>Verify the pair while disarmed to select an output.</p>}
      {selected !== primary && <Button size="sm" disabled={!disarmed || !!action?.busy}
        onClick={() => void verifyPair(primary, false)}>Verify and select primary</Button>}
      {selected !== reserve && <Button size="sm" disabled={!disarmed || !!action?.busy}
        onClick={() => void verifyPair(primary, true)}>Verify and switch to reserve</Button>}
      {action?.primary === primary && <p role="status">{action.message}</p>}
    </>;
  }

  return <>
    <p className="studio-panel-copy">
      {show?.armed ? "Show armed." : "Show disarmed."} Routes are listed after installation. Armed means permitted to send.
    </p>
    {isDesktop && show?.required && <div className="studio-panel-actions">
      <Button variant={show.armed ? "danger" : "default"} size="sm" disabled={show.handover || show.restore_blocked}
        onClick={() => void changeArming(!show.armed)}>{show.armed ? "Disarm show" : "Arm show"}</Button>
    </div>}
    {armError && <p role="status" className="studio-panel-copy">{armError}</p>}
    {!isDesktop && <p className="studio-panel-copy">Open the desktop app to inspect installed routes.</p>}
    {readError && <p className="studio-panel-copy" role="status">Route status unavailable. {readError}</p>}
    {snapshot && !readError && <>
      {snapshot.restoring && <p role="status">Restoring the installed graph…</p>}
      {snapshot.restore_error && <p className="studio-panel-copy" role="status">{snapshot.restore_error}</p>}
      {snapshot.installed && <p className="studio-panel-copy">
        Installed revision {snapshot.revision} · {draftMatches ? "Draft matches" : "Separate from your draft"}
      </p>}
      <div className="studio-panel-actions">
        {snapshot.installed && !draftMatches && <Button size="sm" onClick={onLoadInstalled}>Open installed graph as draft</Button>}
        {snapshot.can_retry_restore && <Button size="sm" disabled={!disarmed || recoveryBusy} onClick={() => void recover("studio_retry_restore")}>Retry restore</Button>}
        {snapshot.can_rollback && <Button size="sm" disabled={!disarmed || recoveryBusy} onClick={() => void recover("studio_rollback")}>Roll back deployment</Button>}
      </div>
      <details className="studio-panel-section" aria-label="Master source settings">
        <summary>Master source · {snapshot.master.selected ? `Deck ${snapshot.master.selected}` :
          snapshot.master.candidate ? `Confirming deck ${snapshot.master.candidate}` : "Waiting for a unique source"}</summary>
        <form key={JSON.stringify(snapshot.master.policy)} className="studio-quick-form" onSubmit={(event) => void setMaster(event)}>
          <label>Source
            <select className="field" name="pinned" defaultValue={snapshot.master.policy.pinned_deck ?? ""}>
              <option value="">Automatic</option>
              {[1, 2, 3, 4, 5, 6].map((deck) => <option key={deck} value={deck}>Pin deck {deck}</option>)}
            </select>
          </label>
          <label>Allow a single playing on-air deck when no master is announced
            <input type="checkbox" name="fallback" defaultChecked={snapshot.master.policy.on_air_fallback} />
          </label>
          <label>Confirmation time (ms)
            <input className="field" type="number" name="settle" min="100" max="5000" defaultValue={snapshot.master.policy.settle_ms} required />
          </label>
          <Button type="submit" size="sm" disabled={!disarmed || show?.restore_blocked || recoveryBusy}>Apply master settings</Button>
        </form>
      </details>
      {snapshot.error && <p className="studio-panel-copy" role="status">{snapshot.error}</p>}
      {snapshot.routes.length === 0 && <p className="studio-panel-copy">
        {snapshot.installed ? "The installed graph has no output routes." : "Run a graph to install its routes."}
      </p>}
      <div className="studio-route-list">
        {snapshot.routes.map((route) => <div className="studio-route-row" key={route.node}>
          <div><strong>{route.protocol}</strong><span data-state={route.status}>{route.status}</span></div>
          <code>{route.target}</code>
          {route.detail && <p>{route.detail}</p>}
          {route.reserve && route.primary && reserveControls(route.primary, route.reserve, route.status === "Unavailable" ? null : route.target)}
        </div>)}
        {ltc && <div className="studio-route-row">
          <div><strong>Legacy LTC</strong><span>{ltc.signal_active ? "Generating" : ltc.running ? "Muted" : "Stopped"}</span></div>
          <code>{defaultAudio ?? "Default audio output"}</code>
          {ltc.running && <Button size="sm" disabled={!disarmed} onClick={() => void stopLegacyLtc()}>Stop manual LTC</Button>}
          {ltcDeck != null && defaultRate && defaultAudio &&
            <Button size="sm" onClick={() => onMigrateLtc({ deck: ltcDeck, device: defaultAudio, rate: defaultRate, native: ltc.native_deck != null })}>Move to graph</Button>}
        </div>}
      </div>
    </>}
    <div className="studio-panel-section studio-panel-actions">
      <Button size="sm" onClick={onOpen}>Import route file</Button>
      <Button size="sm" onClick={onReadSaved}>Import saved legacy draft</Button>
    </div>
  </>;
}
