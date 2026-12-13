import { dirname, join } from "@std/path";
import { BaseStorage, type Storage } from "@evex/linejs/storage";

let temporarySequence = 0;
const ensuredDirs = new Set<string>();

/** Ensure application-owned directories are private on Unix-like systems. */
export async function ensurePrivateDir(path: string): Promise<void> {
  if (ensuredDirs.has(path)) return;
  await Deno.mkdir(path, { recursive: true, mode: 0o700 });
  if (Deno.build.os !== "windows") {
    await Deno.chmod(path, 0o700);
  }
  ensuredDirs.add(path);
}

function temporaryPath(path: string): string {
  temporarySequence += 1;
  return join(
    dirname(path),
    `.${
      path.split(/[\\/]/).pop() ?? "data"
    }.${Deno.pid}.${temporarySequence}.tmp`,
  );
}

/**
 * Durably replace a text file. A crash can leave the previous complete file or
 * the new complete file, but never a partially-written JSON document.
 */
export async function atomicWriteTextFile(
  path: string,
  contents: string,
  mode = 0o600,
): Promise<void> {
  await ensurePrivateDir(dirname(path));
  const temporary = temporaryPath(path);
  try {
    const file = await Deno.open(temporary, {
      createNew: true,
      write: true,
      mode,
    });
    try {
      await file.write(new TextEncoder().encode(contents));
      await file.sync();
    } finally {
      file.close();
    }
    if (Deno.build.os !== "windows") {
      await Deno.chmod(temporary, mode);
    }
    await Deno.rename(temporary, path);
  } catch (error) {
    try {
      await Deno.remove(temporary);
    } catch { /* best effort */ }
    throw error;
  }
}

export async function atomicWriteJson(
  path: string,
  value: unknown,
): Promise<void> {
  await atomicWriteTextFile(path, JSON.stringify(value));
}

export async function writePrivateTextFile(
  path: string,
  contents: string,
): Promise<void> {
  await atomicWriteTextFile(path, contents, 0o600);
}

export async function readPrivateTextFile(path: string): Promise<string> {
  if (Deno.build.os !== "windows") {
    const st = await Deno.stat(path);
    if (st.mode !== null && (st.mode & 0o777) !== 0o600) {
      await Deno.chmod(path, 0o600);
    }
  }
  return await Deno.readTextFile(path);
}

/**
 * In-memory cached replacement for linejs's FileStorage with debounced atomic writes.
 * Avoids re-reading and parsing linejs-storage.json on every E2EE decrypt and getReqseq().
 */
export class CachedFileStorage extends BaseStorage {
  private readonly path: string;
  private readonly flushDelayMs: number;
  private readonly data = new Map<Storage["Key"], Storage["Value"]>();
  private dirty = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private flushInFlight: Promise<void> = Promise.resolve();

  constructor(path: string, flushDelayMs = 50) {
    super();
    this.path = path;
    this.flushDelayMs = flushDelayMs;
    try {
      const raw = Deno.readTextFileSync(path);
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        for (const [k, v] of Object.entries(parsed)) {
          this.data.set(k as Storage["Key"], v as Storage["Value"]);
        }
      }
    } catch {
      /* file does not exist yet or is corrupt; start empty */
    }
  }

  private scheduleFlush(): void {
    this.dirty = true;
    if (this.timer !== null) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.flushNow();
    }, this.flushDelayMs);
  }

  private flushNow(): Promise<void> {
    if (!this.dirty) return this.flushInFlight;
    this.dirty = false;
    const snapshot = Object.fromEntries(this.data);
    this.flushInFlight = this.flushInFlight
      .catch(() => {})
      .then(() => atomicWriteJson(this.path, snapshot))
      .catch((error) => {
        console.error("[CachedFileStorage] flush failed:", error);
      });
    return this.flushInFlight;
  }

  async flush(): Promise<void> {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    while (this.dirty) {
      await this.flushNow();
    }
    await this.flushInFlight;
  }

  override set(key: Storage["Key"], value: Storage["Value"]): Promise<void> {
    this.data.set(key, value);
    this.scheduleFlush();
    return Promise.resolve();
  }

  override get(key: Storage["Key"]): Promise<Storage["Value"] | undefined> {
    return Promise.resolve(this.data.get(key));
  }

  override delete(key: Storage["Key"]): Promise<void> {
    if (this.data.delete(key)) {
      this.scheduleFlush();
    }
    return Promise.resolve();
  }

  override clear(): Promise<void> {
    if (this.data.size > 0) {
      this.data.clear();
      this.scheduleFlush();
    }
    return Promise.resolve();
  }

  getAll(): Record<Storage["Key"], Storage["Value"]> {
    return Object.fromEntries(this.data);
  }

  override async migrate(storage: BaseStorage): Promise<void> {
    const kv = this.getAll();
    for (const key in kv) {
      if (Object.prototype.hasOwnProperty.call(kv, key)) {
        await storage.set(key, kv[key]);
      }
    }
  }
}
