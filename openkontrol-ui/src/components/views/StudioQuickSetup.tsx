import { useState, type FormEvent } from "react";
import { AudioLines, Film, Radio, Waves } from "lucide-react";
import { Button } from "../ui/Button";
import { resolumePath, workflowTemplates, type WorkflowId, type WorkflowSettings } from "./studioWorkflows";

const icons = { resolume: Film, ltc: AudioLines, "midi-clock": Waves, "beat-osc": Radio, "deck-osc": Radio };

type Props = {
  inventory: Record<string, string[]>;
  errors: Record<string, string>;
  pending: boolean;
  canRun: boolean;
  onCreate: (settings: WorkflowSettings, deploy: boolean) => Promise<void>;
};

export function StudioQuickSetup({ inventory, errors, pending, canRun, onCreate }: Props) {
  const [selected, setSelected] = useState<WorkflowId | null>(null);
  const workflow = workflowTemplates.find(({ id }) => id === selected);

  function settings(form: HTMLFormElement): WorkflowSettings {
    const data = new FormData(form);
    const value = (name: string) => String(data.get(name) ?? "");
    const number = (name: string) => Number(value(name));
    switch (selected) {
      case "resolume":
        return { id: selected, deck: number("deck"), host: value("host"), port: number("udp"), layer: number("layer"), clip: number("clip") };
      case "ltc":
        return { id: selected, source: value("source") === "teensy" ? "teensy" : "native", device: value("device"), frameRate: value("rate") };
      case "midi-clock":
        return { id: selected, deck: value("deck") === "master" ? "master" : number("deck"), port: value("device") };
      case "deck-osc":
        return { id: selected, deck: value("deck") === "all" ? "all" : number("deck"),
          host: value("host"), port: number("udp"), onAir: data.has("onair"),
          reserve: value("reserveHost") || value("reservePort") ? { host: value("reserveHost"), port: number("reservePort") } : null,
        };
      case "beat-osc":
        return { id: selected, deck: number("deck"), host: value("host"), port: number("udp"), path: value("path") };
      default: throw new Error("Choose a workflow template.");
    }
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const submitter = (event.nativeEvent as SubmitEvent).submitter as HTMLButtonElement | null;
    void onCreate(settings(event.currentTarget), submitter?.value === "run");
  }

  if (!workflow) return (
    <>
      <p className="studio-panel-copy">Choose a workflow template. Quick Setup adds its connected nodes to this graph.</p>
      <div className="studio-workflow-list">
        {workflowTemplates.map(({ id, name, description }) => {
          const Icon = icons[id];
          return <button type="button" key={id} onClick={() => setSelected(id)}>
            <Icon size={17} aria-hidden />
            <span><strong>{name}</strong><small>{description}</small></span>
          </button>;
        })}
      </div>
    </>
  );

  const isOsc = selected === "beat-osc" || selected === "resolume" || selected === "deck-osc";
  const deviceKind = selected === "ltc" ? "ltc" : "midi_out";
  const deviceList = inventory[deviceKind];
  const devices = (deviceList ?? []).filter((name, index, items) => items.indexOf(name) === index);
  return (
    <form key={selected} className="studio-quick-form" onSubmit={submit}>
      <div className="studio-panel-actions">
        <Button type="button" onClick={() => setSelected(null)}>All workflows</Button>
        <strong>{workflow.name}</strong>
      </div>
      {selected !== "ltc" && <label>{selected === "midi-clock" ? "Tempo source" : "Source deck"}
        <select name="deck" className="field" defaultValue={selected === "midi-clock" ? "master" : "1"}>
          {selected === "midi-clock" && <option value="master">Current selected master</option>}
          {selected === "deck-osc" && <option value="all">All decks</option>}
          {[1, 2, 3, 4, 5, 6].map((deck) => <option key={deck} value={deck}>Deck {deck}</option>)}
        </select>
      </label>}
      {isOsc && <>
        <label>Receiver IPv4<input name="host" className="field" placeholder="192.0.2.20" required /></label>
        <label>UDP port<input name="udp" className="field" type="number" min="1" max="65535"
          defaultValue={selected === "resolume" ? 7000 : undefined} required /></label>
      </>}
      {selected === "deck-osc" && <>
        <label>Require verified on-air <input type="checkbox" name="onair" /></label>
        <label>Reserve IPv4 (optional)<input name="reserveHost" className="field" /></label>
        <label>Reserve UDP port<input name="reservePort" className="field" type="number" min="1" max="65535" /></label>
        <p className="studio-panel-copy">After installation, verify the pair from Active routes while disarmed.</p>
      </>}
      {selected === "resolume" && <>
        <div className="studio-quick-pair">
          <label>Layer<input name="layer" className="field" type="number" min="1" max="65535" defaultValue="1" required /></label>
          <label>Clip slot<input name="clip" className="field" type="number" min="1" max="65535" defaultValue="1" required /></label>
        </div>
        <p className="studio-panel-copy">Enable OSC input in Resolume and check the clip address in Edit OSC. For example <code>{resolumePath(1, 1)}</code>.</p>
      </>}
      {selected === "beat-osc" && <label>OSC address<input name="path" className="field" placeholder="/visuals/beat" required /></label>}
      {selected === "ltc" && <>
        <label>Position feed<select name="source" className="field" defaultValue="native">
          <option value="native">DJ Link absolute position</option><option value="teensy">Teensy simulator</option>
        </select></label>
        <label>Frame rate<select name="rate" className="field" defaultValue="25">
          {["24", "25", "29.97", "29.97 DF", "30"].map((rate) => <option key={rate}>{rate}</option>)}
        </select></label>
      </>}
      {!isOsc && <>
        <label>{selected === "ltc" ? "Audio output" : "MIDI output"}<select name="device" className="field" defaultValue="" required>
          <option value="">Select a device</option>
          {devices.map((device) => {
            const ambiguous = (deviceList ?? []).filter((name) => name === device).length !== 1;
            return <option key={device} disabled={ambiguous} value={device}>{device}{ambiguous ? " (duplicate name)" : ""}</option>;
          })}
        </select></label>
        {devices.length === 0 && <p className="studio-panel-copy" role="status">
          {errors[deviceKind] || (deviceList ? "No matching output devices are available." : "Checking available devices...")}
        </p>}
      </>}
      <div className="studio-panel-actions">
        <Button type="submit" value="add" disabled={pending}>Add to graph</Button>
        <Button type="submit" value="run" disabled={pending || !canRun}>Add &amp; run</Button>
      </div>
      <p className="studio-panel-copy">Run installs the entire graph. The show must be disarmed to install and explicitly armed to send.</p>
    </form>
  );
}
