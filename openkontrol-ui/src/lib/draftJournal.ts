export interface DraftRevision<T> {
  revision: number;
  savedAt: number;
  draft: T;
}

export class DraftJournal<T> {
  constructor(
    private readonly storage: Storage,
    private readonly prefix: string,
    private readonly decode: (data: unknown) => T,
  ) {}

  read() {
    const entries: { slot: number; record: DraftRevision<T> }[] = [];
    let damaged = false;
    for (const slot of [0, 1]) {
      const data = this.storage.getItem(`${this.prefix}.${slot}`);
      if (data === null) continue;
      try {
        const { version, revision, savedAt, draft } = JSON.parse(data);
        if (version !== 1 || !Number.isSafeInteger(revision) || revision < 1 || !Number.isFinite(savedAt)) {
          throw new Error("Invalid draft revision");
        }
        entries.push({ slot, record: { revision, savedAt, draft: this.decode(draft) } });
      } catch {
        damaged = true;
      }
    }
    entries.sort((a, b) => b.record.revision - a.record.revision);
    return { entries, damaged };
  }

  write(draft: T) {
    const { entries } = this.read();
    const latest = entries[0];
    if (latest && JSON.stringify(latest.record.draft) === JSON.stringify(draft)) return;
    const slot = latest?.slot === 0 ? 1 : 0;
    const record = { version: 1, revision: (latest?.record.revision ?? 0) + 1, savedAt: Date.now(), draft };
    this.storage.setItem(`${this.prefix}.${slot}`, JSON.stringify(record));
  }

  checkpoints(): DraftRevision<T>[] {
    const stored = this.storage.getItem(`${this.prefix}.checkpoints`);
    if (!stored) return [];
    const records: unknown = JSON.parse(stored);
    if (!Array.isArray(records)) throw new Error("Invalid checkpoint history");
    return records.map(({ revision, savedAt, draft }) => {
      if (!Number.isSafeInteger(revision) || revision < 1 || !Number.isFinite(savedAt)) {
        throw new Error("Invalid checkpoint");
      }
      return { revision, savedAt, draft: this.decode(draft) };
    });
  }

  checkpoint(draft: T) {
    const previous = this.checkpoints();
    const record = { revision: (previous[0]?.revision ?? 0) + 1, savedAt: Date.now(), draft };
    const history = [record, ...previous.slice(0, 3)];
    this.storage.setItem(`${this.prefix}.checkpoints`, JSON.stringify(history));
    return history;
  }
}
