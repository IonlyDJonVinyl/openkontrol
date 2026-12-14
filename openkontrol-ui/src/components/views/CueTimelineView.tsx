import { invoke } from "@tauri-apps/api/tauri";
import { open } from "@tauri-apps/api/dialog";
import { useEffect, useMemo, useRef, useState } from "react";
import { isDesktop } from "../../lib/api";
import { useDraftJournal } from "../../lib/useDraftJournal";
import { useStore } from "../../stores/useStore";
import { Button } from "../ui/Button";
import { AnalysisWaveform, type WaveformPreview, type GridBeat, type TrackAnalysis as Analysis } from "../live/AnalysisWaveform";

type Cue = { id: string; track: string; name: string; deck: number | null; unit: "seconds" | "beat" | "bar"; at: number };
type MediaProfile = { id: string; name: string };
type MediaMount = { player: number; slot: "usb" | "sd"; mount: string; source: string; profile: MediaProfile | null };
type RecordedMount = Omit<MediaMount, "profile"> & { first_ms: number };
type Project = { version: 1; name: string; cues: Cue[]; media?: MediaProfile[]; analyses?: Analysis[] };
type ExportTrack = Pick<Analysis, "record" | "title" | "duration_seconds">;
type ExportSelection = { token: string; tracks: number; profile: MediaProfile };
type RehearsalHit = { cue_id: string; deck: number; recording_ms: number; position: number };
type RehearsalReport = {
  hits: RehearsalHit[];
  graph_revision: number | null;
  planned_outputs: { node: string; kind: string; count: number; first_ms: number | null }[];
  unavailable_nodes: string[];
  unconfirmed_native_media: boolean;
};
type Track = { id: string; deck: number | null; title: string; duration: number; native?: boolean; position?: number | null; grid_position?: boolean };
const trackKey = (track: Track) => track.deck == null ? track.id : String(track.deck);
const noBeats: GridBeat[] = [];
const byte = (value: unknown) => Number.isInteger(value) && Number(value) >= 0 && Number(value) <= 255;

function validPreview(preview: WaveformPreview | null) {
  if (preview === null) return true;
  if (!preview || !Array.isArray(preview.points) || preview.points.length < 1 || preview.points.length > 1200) return false;
  if (preview.kind === "blue") return preview.points.every(byte);
  if (preview.kind !== "rgb" && preview.kind !== "three_band") return false;
  return preview.points.every((point) => Array.isArray(point) && point.length === (preview.kind === "rgb" ? 4 : 3) && point.every(byte));
}
const empty = (): Project => ({ version: 1, name: "Show", cues: [] });
function decode(value: unknown): Project {
  const project = value as Project | null;
  if (!project || project.version !== 1 || typeof project.name !== "string" || !Array.isArray(project.cues)
    || project.cues.length > 512 || project.cues.some((cue) => !cue || typeof cue.id !== "string"
      || typeof cue.track !== "string" || typeof cue.name !== "string"
      || !["seconds", "beat", "bar"].includes(cue.unit) || !Number.isFinite(cue.at))) throw new Error("Invalid cue project");
  if (project.media !== undefined && (!Array.isArray(project.media) || project.media.length > 32
    || project.media.some((profile) => !profile || typeof profile.id !== "string" || typeof profile.name !== "string"))) {
    throw new Error("Invalid media profiles");
  }
  if (project.analyses !== undefined && (!Array.isArray(project.analyses) || project.analyses.length > 512
    || project.analyses.some((item) => !item || typeof item.track !== "string" || typeof item.library !== "string"
      || typeof item.title !== "string" || !Number.isInteger(item.record) || !Number.isInteger(item.duration_seconds)
      || item.duration_seconds < 1 || !validPreview(item.waveform) || !Array.isArray(item.grid) || item.grid.length > 32768
      || !item.grid.every((beat) => Array.isArray(beat) && beat.length === 2 && Number.isInteger(beat[0])
        && beat[0] >= 0 && beat[0] < (item.duration_seconds + 1) * 1000 && [1, 2, 3, 4].includes(beat[1]))))) {
    throw new Error("Invalid rekordbox analysis");
  }
  return project;
}

export default function CueTimelineView() {
  const { draft, setDraft, storageMessage } = useDraftJournal("openkontrol.cues", decode, empty);
  const [tracks, setTracks] = useState<Track[]>([]);
  const [mounts, setMounts] = useState<MediaMount[]>([]);
  const [selectedMount, selectMount] = useState("");
  const [selectedProfile, selectProfile] = useState("");
  const [profileName, setProfileName] = useState("");
  const [binding, setBinding] = useState(false);
  const [selected, select] = useState("");
  const [preview, setPreview] = useState(0);
  const [message, setMessage] = useState("");
  const [installed, setInstalled] = useState<Project | null>(null);
  const [installedRevision, setInstalledRevision] = useState(0);
  const [installedAnalysis, setInstalledAnalysis] = useState<Analysis | null>(null);
  const [exportSelection, selectExport] = useState<ExportSelection | null>(null);
  const [exportTracks, setExportTracks] = useState<ExportTrack[]>([]);
  const [exportQuery, setExportQuery] = useState("");
  const [exportRecord, selectRecord] = useState("");
  const [importing, setImporting] = useState(false);
  const [recordings, setRecordings] = useState<string[]>([]);
  const [recording, setRecording] = useState("");
  const [recordedMounts, setRecordedMounts] = useState<RecordedMount[]>([]);
  const [rehearsalMedia, setRehearsalMedia] = useState<Record<string, string>>({});
  const [readingRecording, setReadingRecording] = useState(false);
  const [rehearsal, setRehearsal] = useState<{ report: RehearsalReport; names: Map<string, string> } | null>(null);
  const [rehearsing, setRehearsing] = useState(false);
  const waveformLane = useRef<HTMLDivElement>(null);
  const markerDrag = useRef<string | null>(null);
  const show = useStore((s) => s.show);
  const canEditLive = isDesktop && !!show?.required && !show.armed && !show.handover && !show.restore_blocked;
  const media = draft.media ?? [];
  const mount = mounts.find((entry) => entry.mount === selectedMount);
  const profile = media.find((entry) => entry.id === selectedProfile);
  const libraryTracks: Track[] = (draft.analyses ?? []).map((analysis) => ({
    id: analysis.track, deck: null, title: analysis.title, duration: analysis.duration_seconds, native: true,
  }));
  const availableTracks = [...tracks, ...libraryTracks];
  const track = availableTracks.find((entry) => trackKey(entry) === selected) ?? availableTracks[0];
  const waveform = useStore((s) => track?.deck != null ? s.waveforms.get(track.deck) : undefined);
  const simulatorPosition = useStore((s) => track?.deck != null ? s.deckStates.get(track.deck)?.position_seconds : undefined);
  const position = track?.native ? track.position : simulatorPosition;
  const analysis = track?.native ? (draft.analyses?.find((item) => item.track === track.id)
    ?? (installedAnalysis?.track === track.id ? installedAnalysis : null)) : null;
  const aligned = analysis && track && Math.abs(analysis.duration_seconds - track.duration) <= 1 ? analysis : null;
  const grid = aligned?.grid ?? noBeats;
  const bars = useMemo(() => grid.filter(([, phase]) => phase === 1), [grid]);
  const cues = draft.cues.filter((cue) => track ? cue.track === track.id : true);

  useEffect(() => {
    setPreview(0);
    markerDrag.current = null;
  }, [track?.id]);
  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    async function refresh() {
      try {
        const snapshot = await invoke<{ tracks: Track[]; project: Project | null; mounts: MediaMount[]; revision: number }>("cue_state");
        if (active) {
          setTracks(snapshot.tracks);
          setInstalled(snapshot.project);
          setInstalledRevision(snapshot.revision);
          setMounts(snapshot.mounts);
        }
      } catch (error) { if (active) setMessage(String(error)); }
    }
    void refresh();
    void invoke<string[]>("recording_list").then((files) => {
      if (active) setRecordings(files);
    }).catch((error) => { if (active) setMessage(String(error)); });
    const timer = window.setInterval(refresh, 500);
    return () => { active = false; window.clearInterval(timer); };
  }, []);
  useEffect(() => {
    const id = track?.native && track.deck !== null ? track.id : undefined;
    if (!isDesktop || !id) return;
    let active = true;
    void invoke<Analysis | null>("cue_track_analysis", { track: id }).then((result) => {
      if (active) setInstalledAnalysis(result);
    }).catch((error) => { if (active) setMessage(String(error)); });
    return () => { active = false; };
  }, [track?.id, track?.deck, track?.native, installedRevision]);
  useEffect(() => {
    if (!exportSelection) return;
    let active = true;
    const timer = window.setTimeout(() => {
      void invoke<ExportTrack[]>("cue_search_export", { token: exportSelection.token, query: exportQuery }).then((items) => {
        if (active) setExportTracks(items);
      }).catch((error) => { if (active) setMessage(String(error)); });
    }, 140);
    return () => { active = false; window.clearTimeout(timer); };
  }, [exportSelection, exportQuery]);
  useEffect(() => {
    if (!isDesktop || !recording) return;
    let active = true;
    setReadingRecording(true);
    void invoke<RecordedMount[]>("cue_rehearsal_media", { filename: recording }).then((result) => {
      if (active) setRecordedMounts(result);
    }).catch((error) => { if (active) setMessage(String(error)); })
      .finally(() => { if (active) setReadingRecording(false); });
    return () => { active = false; };
  }, [recording]);
  function addMediaProfile() {
    const name = profileName.trim();
    if (!name || media.length >= 32 || media.some((item) => item.name.toLowerCase() === name.toLowerCase())) return;
    const created = { id: crypto.randomUUID(), name };
    setDraft((project) => ({ ...project, media: [...(project.media ?? []), created] }));
    selectProfile(created.id);
    setProfileName("");
  }
  async function bindMedia(profile: MediaProfile | null) {
    if (!mount || !canEditLive || binding) return;
    setBinding(true);
    try {
      await invoke("cue_bind_media", { player: mount.player, slot: mount.slot, mount: mount.mount, profile });
      setMessage(profile ? `Confirmed ${profile.name} at deck ${mount.player} ${mount.slot.toUpperCase()}.` : "Media confirmation cleared.");
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBinding(false);
    }
  }
  async function openExport() {
    if (!profile || importing) return;
    setImporting(true);
    try {
      const filename = await open({ multiple: false, filters: [{ name: "rekordbox Device Library", extensions: ["pdb"] }] });
      if (typeof filename !== "string") return;
      const opened = await invoke<Omit<ExportSelection, "profile">>("cue_open_export", { filename });
      selectExport({ ...opened, profile });
      setExportTracks([]);
      setExportQuery("");
      selectRecord("");
      setMessage(opened.tracks ? "" : "This export has no tracks with analysis files.");
    } catch (error) { setMessage(String(error)); }
    finally { setImporting(false); }
  }
  async function importAnalysis() {
    if (!exportSelection || !exportRecord || importing) return;
    setImporting(true);
    try {
      const item = await invoke<Analysis>("cue_import_analysis", {
        token: exportSelection.token, record: Number(exportRecord), library: exportSelection.profile.id,
      });
      setDraft((project) => {
        if (!project.media?.some(({ id }) => id === item.library)) return project;
        const remaining = (project.analyses ?? []).filter(({ track }) => track !== item.track);
        return { ...project, analyses: [...remaining, item] };
      });
      select(item.track);
      setMessage(`Imported analysis for ${item.title}.`);
    } catch (error) { setMessage(String(error)); }
    finally { setImporting(false); }
  }
  function update(id: string, changes: Partial<Cue>) {
    setDraft((project) => ({ ...project, cues: project.cues.map((cue) => cue.id === id ? { ...cue, ...changes } : cue) }));
  }
  function add(at: number) {
    if (!track || draft.cues.length >= 512) return;
    setDraft((project) => ({ ...project, cues: [...project.cues, {
      id: crypto.randomUUID(), track: track.id, deck: track.deck, name: "Cue", unit: "seconds", at,
    }] }));
  }
  function positionAt(clientX: number) {
    const bounds = waveformLane.current?.getBoundingClientRect();
    if (!track || !bounds?.width) return preview;
    const fraction = Math.max(0, Math.min(1, (clientX - bounds.left) / bounds.width));
    return Math.round(fraction * track.duration * 100) / 100;
  }

  function cueTime(cue: Cue) {
    if (cue.unit === "seconds") return cue.at;
    const beat = (cue.unit === "bar" ? bars : grid)[cue.at - 1];
    return beat ? beat[0] / 1000 : undefined;
  }

  function cueValue(unit: Cue["unit"], time: number) {
    if (unit === "seconds") return time;
    const beats = unit === "bar" ? bars : grid;
    if (!beats.length) return 1;
    let first = 0;
    let last = beats.length - 1;
    const milliseconds = time * 1000;
    while (first < last) {
      const middle = Math.floor((first + last) / 2);
      if (beats[middle][0] < milliseconds) first = middle + 1;
      else last = middle;
    }
    if (first > 0 && milliseconds - beats[first - 1][0] <= beats[first][0] - milliseconds) return first;
    return first + 1;
  }

  async function runRehearsal() {
    if (!recording || rehearsing) return;
    setRehearsing(true);
    setRehearsal(null);
    setMessage("");
    const names = new Map(draft.cues.map(({ id, name }) => [id, name]));
    try {
      const selectedMedia = Object.fromEntries(Object.entries(rehearsalMedia).filter(([, id]) =>
        media.some((profile) => profile.id === id)));
      const report = await invoke<RehearsalReport>("cue_rehearse", { project: draft, filename: recording, media: selectedMedia });
      setRehearsal({ report, names });
    } catch (error) { setMessage(String(error)); }
    finally { setRehearsing(false); }
  }

  return <section className="p-5 space-y-4 text-white" aria-label="Cue timeline">
    <div className="flex flex-wrap items-center gap-3">
      <label>Draft project <input className="field" value={draft.name} maxLength={100}
        onChange={(event) => setDraft({ ...draft, name: event.target.value })} /></label>
      <label>Track <select aria-label="Cue track" className="field" value={track ? trackKey(track) : ""} onChange={(event) => { select(event.target.value); setPreview(0); }}>
        {!track && <option value="">Waiting for an identified track</option>}
        {tracks.length > 0 && <optgroup label="Live decks">
          {tracks.map((item) => <option value={trackKey(item)} key={trackKey(item)}>Deck {item.deck} · {item.title}</option>)}
        </optgroup>}
        {libraryTracks.length > 0 && <optgroup label="Imported tracks">
          {libraryTracks.map((item) => <option value={item.id} key={item.id}>{item.title}</option>)}
        </optgroup>}
      </select></label>
      <Button disabled={!track} onClick={() => add(preview)}>Add cue at cursor</Button>
      <Button disabled={!canEditLive} onClick={async () => {
        try { await invoke("cue_apply", { project: draft }); setMessage("Cue project loaded."); }
        catch (error) { setMessage(String(error)); }
      }}>Install cue project</Button>
      <Button onClick={() => {
        const url = URL.createObjectURL(new Blob([JSON.stringify(draft)], { type: "application/json" }));
        const link = document.createElement("a"); link.href = url; link.download = "openkontrol-cues.json"; link.click();
        window.setTimeout(() => URL.revokeObjectURL(url), 1000);
      }}>Export project</Button>
      <label>Import project <input type="file" accept=".json,application/json" onChange={async (event) => {
        const file = event.target.files?.[0]; event.target.value = "";
        if (!file) return;
        try {
          if (file.size > 8 * 1024 * 1024) throw new Error("Cue file exceeds 8 MiB");
          setDraft(decode(JSON.parse(await file.text()))); setMessage("Cue project imported as draft.");
        } catch (error) { setMessage(String(error)); }
      }} /></label>
    </div>
    <div className="flex flex-wrap items-center gap-2">
      <p className="text-[var(--text-2)]">{installed ? `Installed cue project: ${installed.name} · ${installed.cues.length} cues` : "No cue project installed."}</p>
      {installed && <Button onClick={async () => {
        if ((draft.cues.length || media.length) && !window.confirm("Replace the current cue draft with the installed project?")) return;
        try {
          const project = await invoke<Project | null>("cue_installed_project");
          if (!project) throw new Error("There is no installed cue project.");
          setDraft(project);
          setMessage("Installed project opened as draft.");
        } catch (error) { setMessage(String(error)); }
      }}>Open installed project</Button>}
    </div>
    <details className="border border-line p-3" open={mounts.length > 0 ? true : undefined}>
      <summary className="cursor-pointer">CDJ media profiles</summary>
      <p className="mt-2 text-[var(--text-2)]">Use one profile for each rekordbox export. Confirm its current USB or SD slot while disarmed. Install the cue project to enable matching live cues.</p>
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <input aria-label="Media profile name" className="field" placeholder="New export name" maxLength={70} value={profileName} onChange={(event) => setProfileName(event.target.value)} />
        <Button onClick={addMediaProfile} disabled={!profileName.trim() || media.length >= 32 || media.some((item) => item.name.toLowerCase() === profileName.trim().toLowerCase())}>Add profile</Button>
      </div>
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <label>Media <select aria-label="Mounted media slot" className="field" value={mount ? selectedMount : ""} onChange={(event) => selectMount(event.target.value)}>
          <option value="">{mounts.length ? "Select a mounted slot" : "Waiting for a USB or SD slot"}</option>
          {mounts.map((entry) => <option key={entry.mount} value={entry.mount}>
            {entry.player} · {entry.slot.toUpperCase()} · {entry.source}{entry.profile ? ` · ${entry.profile.name}` : ""}
          </option>)}
        </select></label>
        <label>Export <select aria-label="Media profile" className="field" value={profile ? selectedProfile : ""} onChange={(event) => selectProfile(event.target.value)}>
          <option value="">Select a media profile</option>
          {media.map((entry) => <option key={entry.id} value={entry.id}>{entry.name}</option>)}
        </select></label>
        <Button disabled={!mount || !profile || !canEditLive || binding} onClick={() => profile && void bindMedia(profile)}>Confirm mounted media</Button>
        <Button disabled={!isDesktop || !profile || importing} onClick={() => void openExport()}>Open rekordbox export</Button>
        {mount?.profile && <Button disabled={!canEditLive || binding} onClick={() => void bindMedia(null)}>Clear confirmation</Button>}
      </div>
      {mount?.profile && <p className="mt-2 text-[var(--text-2)]">
        {installed?.media?.some(({ id }) => id === mount.profile?.id) ? "Media confirmed." : "Media confirmed for editing. Install this cue project before arming."}
      </p>}
      {exportSelection && <div className="mt-3 border-t border-line pt-3 space-y-2" aria-label="Record selection">
        <p>{exportSelection.profile.name} · {exportSelection.tracks} analyzed tracks</p>
        <div className="flex flex-wrap items-center gap-2">
          <input aria-label="Search rekordbox tracks" className="field" placeholder="Search title or record #" maxLength={100}
            value={exportQuery} onChange={(event) => {
              setExportQuery(event.target.value); setExportTracks([]); selectRecord("");
            }} />
          <select aria-label="rekordbox track" className="field" value={exportRecord} onChange={(event) => selectRecord(event.target.value)}>
            <option value="">{exportTracks.length ? "Select a track" : "No results"}</option>
            {exportTracks.map((item) => <option key={item.record} value={item.record}>{item.title} · #{item.record}</option>)}
          </select>
          <Button disabled={importing || !exportRecord || !media.some(({ id }) => id === exportSelection.profile.id)
            || ((draft.analyses?.length ?? 0) >= 512 && !draft.analyses?.some(({ library, record }) =>
              library === exportSelection.profile.id && record === Number(exportRecord)))}
            onClick={() => void importAnalysis()}>{importing ? "Reading…" : "Import track analysis"}</Button>
        </div>
      </div>}
    </details>
    {track && <div className="space-y-2">
      <div ref={waveformLane} className="relative h-32 border border-line bg-[#090d15]" aria-label="Track timeline"
        onPointerDown={(event) => setPreview(positionAt(event.clientX))}>
        <div className="absolute inset-0 flex items-center" aria-hidden>
          {!track.native && waveform?.title === track.title && waveform.peaks.map((peak, index) =>
            <div key={index} className="flex-1 bg-[#5ea9f4]" style={{ height: `${Math.min(100, peak / 2.55)}%` }} />)}
        </div>
        {aligned && <AnalysisWaveform waveform={aligned.waveform} grid={grid} duration={track.duration} />}
        {cues.flatMap((cue) => {
          const timestamp = cueTime(cue);
          if (timestamp === undefined || timestamp > track.duration) return [];
          return [
          <button type="button" key={cue.id} className="absolute top-0 h-full touch-none cursor-ew-resize border-l-2 border-[#ffbf60] px-1 text-left align-top"
            style={{ left: `${100 * timestamp / track.duration}%` }} title={cue.name}
            onPointerDown={(event) => {
              if (event.button !== 0) return;
              event.stopPropagation();
              setPreview(timestamp);
              markerDrag.current = cue.id;
              event.currentTarget.setPointerCapture(event.pointerId);
            }}
            onPointerMove={(event) => {
              if (markerDrag.current !== cue.id || !event.currentTarget.hasPointerCapture(event.pointerId)) return;
              const at = cueValue(cue.unit, positionAt(event.clientX));
              setPreview(cueTime({ ...cue, at }) ?? timestamp);
              update(cue.id, { at });
            }}
            onLostPointerCapture={() => { markerDrag.current = null; }}
            onKeyDown={(event) => {
              if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
              event.preventDefault();
              const minimum = cue.unit === "seconds" ? 0 : 1;
              const maximum = cue.unit === "seconds" ? track.duration : cue.unit === "beat" ? grid.length : bars.length;
              const step = cue.unit === "seconds" && !event.shiftKey ? 0.05 : 1;
              const at = Math.round(Math.max(minimum, Math.min(maximum, cue.at + (event.key === "ArrowLeft" ? -step : step))) * 100) / 100;
              update(cue.id, { at });
              setPreview(cueTime({ ...cue, at }) ?? timestamp);
            }}>{cue.name}</button>];
        })}
        <span aria-hidden className="absolute inset-y-0 border-l border-[#7ebbf6] pointer-events-none"
          style={{ left: `${100 * Math.min(preview, track.duration) / track.duration}%` }} />
        {position != null && <span className="absolute inset-y-0 border-l border-white pointer-events-none"
          style={{ left: `${100 * Math.min(1, Math.max(0, position / track.duration))}%` }} />}
      </div>
      {analysis && !aligned && <p className="text-[#ffcc66]">The export analysis length differs from the live deck. Check the media profile.</p>}
      {track.grid_position && <p className="text-[var(--text-2)]">Beat-grid position · Beat and bar cues available</p>}
      <label className="block">Preview cursor · {preview.toFixed(2)} s
        <input aria-label="Preview position" className="block w-full" type="range" min={0} max={track.duration} step={0.01}
          value={Math.min(preview, track.duration)} onChange={(event) => setPreview(event.target.valueAsNumber)} />
      </label>
    </div>}
    <div className="space-y-2">{cues.map((cue) => <div key={cue.id} className="flex flex-wrap items-center gap-2 border border-line p-2">
      <input className="field" aria-label="Cue name" value={cue.name} maxLength={100} onChange={(event) => update(cue.id, { name: event.target.value })} />
      <select className="field" aria-label="Cue unit" value={cue.unit} onChange={(event) => update(cue.id, {
        unit: event.target.value as Cue["unit"], at: cueValue(event.target.value as Cue["unit"], preview),
      })}><option value="seconds">Seconds</option><option value="beat">Beat</option><option value="bar">Bar</option></select>
      <input className="field w-28" aria-label="Cue position" type="number" min={cue.unit === "seconds" ? 0 : 1}
        step={cue.unit === "seconds" ? 0.01 : 1} value={cue.at} onChange={(event) => {
          if (Number.isFinite(event.target.valueAsNumber)) update(cue.id, { at: event.target.valueAsNumber });
        }} />
      <select className="field" aria-label="Cue deck" value={cue.deck ?? ""} onChange={(event) => update(cue.id, {
        deck: event.target.value ? Number(event.target.value) : null,
      })}><option value="">Tempo master</option>{[1, 2, 3, 4, 5, 6].map((deck) => <option key={deck}>{deck}</option>)}</select>
      <Button onClick={async () => {
        try { await navigator.clipboard.writeText(cue.id); setMessage("Cue ID copied for the Track cue node."); }
        catch { setMessage(cue.id); }
      }}>Copy cue ID</Button>
      <Button onClick={() => setDraft({ ...draft, cues: draft.cues.filter(({ id }) => id !== cue.id) })}>Remove</Button>
    </div>)}</div>
    {isDesktop && <section className="border-t border-line pt-3 space-y-2" aria-label="Cue rehearsal">
      <div className="flex flex-wrap items-center gap-2">
        <label>Recording <select className="field" value={recording} disabled={rehearsing} onChange={(event) => {
          setRecording(event.target.value);
          setRehearsal(null);
          setRecordedMounts([]);
          setRehearsalMedia({});
        }}>
          <option value="">{recordings.length ? "Choose a recording" : "No recordings found"}</option>
          {recordings.map((file) => <option key={file} value={file}>{file}</option>)}
        </select></label>
        <Button disabled={!recording || readingRecording || rehearsing} onClick={() => void runRehearsal()}>{rehearsing ? "Rehearsing…" : "Rehearse draft cues"}</Button>
      </div>
      <p className="text-[var(--text-2)]">Rehearsal evaluates the draft cues and installed graph without opening output devices.</p>
      {recordedMounts.length > 0 && <div className="max-h-44 space-y-2 overflow-auto">
        <p>Match recorded slots to their export profiles for this rehearsal.</p>
        {recordedMounts.map((entry) => <label className="flex flex-wrap items-center gap-2" key={entry.mount}>
          <span>{(entry.first_ms / 1000).toFixed(2)} s · Deck {entry.player} {entry.slot.toUpperCase()} · {entry.source}</span>
          <select className="field" disabled={rehearsing} value={rehearsalMedia[entry.mount] ?? ""}
            onChange={(event) => {
              const profile = event.target.value;
              setRehearsalMedia((previous) => ({ ...previous, [entry.mount]: profile }));
              setRehearsal(null);
            }}>
            <option value="">Skip this mount</option>
            {media.map((profile) => <option key={profile.id} value={profile.id}>{profile.name}</option>)}
          </select>
        </label>)}
      </div>}
      {rehearsal && <div role="status">
        <p>{rehearsal.report.hits.length ? `${rehearsal.report.hits.length} cue hits` : "No cues crossed in this recording."}</p>
        {rehearsal.report.unconfirmed_native_media && <p>Some CDJ cues were unavailable because a recorded mount could not be matched to a media profile.</p>}
        <ul className="max-h-52 overflow-auto">
          {rehearsal.report.hits.map((hit) => <li key={hit.cue_id}>
            {(hit.recording_ms / 1000).toFixed(2)} s · Deck {hit.deck} · {rehearsal.names.get(hit.cue_id)} · {hit.position.toFixed(2)} s
          </li>)}
        </ul>
        {rehearsal.report.graph_revision != null && <div className="mt-3">
          <h3 className="font-semibold">Planned outputs · Graph revision {rehearsal.report.graph_revision}</h3>
          <ul className="max-h-52 overflow-auto">
            {rehearsal.report.planned_outputs.map(({ node, kind, count, first_ms }) => <li key={node}>
              <code>{node}</code> · {kind} · {count} {count === 1 ? "update" : "updates"}
              {first_ms != null && ` · first at ${(first_ms / 1000).toFixed(2)} s`}
            </li>)}
          </ul>
          {!!rehearsal.report.unavailable_nodes.length && <p className="break-words text-[var(--text-2)]">
            Unavailable in this recording: {rehearsal.report.unavailable_nodes.join(", ")}
          </p>}
        </div>}
      </div>}
    </section>}
    {(storageMessage || message) && <p role="status">{storageMessage || message}</p>}
  </section>;
}
