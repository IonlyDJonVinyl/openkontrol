import { invoke } from "@tauri-apps/api/tauri";
import { X } from "lucide-react";
import { useEffect, useState } from "react";
import { isDesktop } from "../../lib/api";
import { Button } from "../ui/Button";

type Installer = { name: string; label: string };
type AvailableUpdate = { version: string; downloads: Installer[] };

export default function UpdateBanner({ disarmed }: { disarmed: boolean }) {
  const [update, setUpdate] = useState<AvailableUpdate | null>(null);
  const [choosing, setChoosing] = useState(false);
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    void invoke<AvailableUpdate | null>("available_startup_update")
      .then((result) => { if (active) setUpdate(result); })
      .catch(() => {});
    return () => { active = false; };
  }, []);

  if (!update || !disarmed) return null;

  async function download(installer: Installer) {
    setOpening(true);
    setError("");
    try {
      await invoke("download_startup_update", { installer: installer.name });
      setChoosing(false);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setOpening(false);
    }
  }

  const multiple = update.downloads.length > 1;
  return (
    <section aria-label="Software update"
      className="shrink-0 flex flex-wrap items-center gap-x-3 gap-y-2 border-b border-line bg-[#101c32] px-4 py-2 text-[14px] text-white">
      <span role="status" className="mr-auto font-semibold">OpenKontrol {update.version} is available.</span>
      <Button variant="primary" size="sm" disabled={opening} aria-expanded={multiple ? choosing : undefined}
        onClick={() => multiple ? setChoosing((current) => !current) : void download(update.downloads[0])}>Update</Button>
      <Button variant="ghost" size="icon" aria-label="Dismiss update" onClick={() => setUpdate(null)}>
        <X size={16} aria-hidden="true" />
      </Button>
      {choosing && (
        <div className="flex basis-full flex-wrap items-center gap-2">
          <span>Use your current installer format.</span>
          {update.downloads.map((installer) => (
            <Button key={installer.name} variant="outline" size="sm" disabled={opening}
              onClick={() => void download(installer)}>{installer.label}</Button>
          ))}
        </div>
      )}
      {error && <span role="alert" className="basis-full text-[#ffcc66]">{error}</span>}
    </section>
  );
}
