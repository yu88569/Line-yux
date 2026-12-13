import type { Client } from "@evex/linejs";
import { join } from "@std/path";
import { profileUrl } from "./contacts.ts";

export type MediaCacheRuntime = {
  getClient: () => Client | null;
  avatarDir: string;
  mediaDir: string;
  thumbMax: number;
  thumbBytes: number;
  previewMaxEdge: number;
  refetchMessageData: (
    chatMid: string,
    messageId: string,
    opts?: { allowNonImage?: boolean },
  ) => Promise<{ buf: Uint8Array; mime: string } | null>;
};

export function createMediaCache(runtime: MediaCacheRuntime) {
  const {
    avatarDir,
    mediaDir,
    thumbMax: THUMB_MAX,
    thumbBytes: THUMB_BYTES,
    previewMaxEdge: PREVIEW_MAX_EDGE,
    refetchMessageData,
  } = runtime;

  async function existingFile(path: string): Promise<string | null> {
    try {
      const st = await Deno.stat(path);
      return st.isFile && st.size > 32 ? path : null;
    } catch {
      return null;
    }
  }

  function isImageBytes(buf: Uint8Array): boolean {
    if (buf.length < 12) return false;
    // JPEG
    if (buf[0] === 0xff && buf[1] === 0xd8 && buf[2] === 0xff) return true;
    // PNG
    if (
      buf[0] === 0x89 && buf[1] === 0x50 && buf[2] === 0x4e && buf[3] === 0x47
    ) {
      return true;
    }
    // GIF
    if (buf[0] === 0x47 && buf[1] === 0x49 && buf[2] === 0x46) return true;
    // WEBP (RIFF....WEBP)
    if (
      buf[0] === 0x52 && buf[1] === 0x49 && buf[2] === 0x46 &&
      buf[3] === 0x46 &&
      buf[8] === 0x57 && buf[9] === 0x45 && buf[10] === 0x42 && buf[11] === 0x50
    ) {
      return true;
    }
    return false;
  }

  async function isImageFile(path: string): Promise<boolean> {
    try {
      const file = await Deno.open(path, { read: true });
      const buf = new Uint8Array(16);
      const n = await file.read(buf);
      file.close();
      if (!n || n < 4) return false;
      return isImageBytes(buf);
    } catch {
      return false;
    }
  }

  async function existingImage(path: string): Promise<string | null> {
    const hit = await existingFile(path);
    if (!hit) return null;
    if (await isImageFile(hit)) return hit;
    try {
      await Deno.remove(hit);
    } catch { /* ignore corrupt/html leftovers */ }
    return null;
  }

  async function writeImageFile(
    dest: string,
    buf: Uint8Array,
  ): Promise<string | null> {
    if (!isImageBytes(buf)) return null;
    const tmp = `${dest}.tmp-${Date.now()}-${
      Math.random().toString(16).slice(2)
    }`;
    try {
      await Deno.writeFile(tmp, buf);
      await Deno.rename(tmp, dest);
    } catch (e) {
      try {
        await Deno.remove(tmp);
      } catch { /* ignore */ }
      throw e;
    }
    return dest;
  }

  const urlInFlight = new Map<string, Promise<string | null>>();
  const thumbInFlight = new Map<string, Promise<string | null>>();
  const validAudioCache = new Map<string, { size: number; mtimeMs: number }>();

  async function cacheUrl(url: string, dest: string): Promise<string | null> {
    const hit = await existingImage(dest);
    if (hit) return hit;
    const inflight = urlInFlight.get(dest);
    if (inflight) return await inflight;
    const task = (async () => {
      try {
        const res = await fetch(url);
        if (!res.ok) return null;
        const ctype = (res.headers.get("content-type") || "").toLowerCase();
        if (
          ctype && !ctype.includes("image") && !ctype.includes("octet-stream")
        ) {
          return null;
        }
        const buf = new Uint8Array(await res.arrayBuffer());
        return await writeImageFile(dest, buf);
      } catch (e) {
        console.error("[cacheUrl]", e);
        return null;
      }
    })();
    urlInFlight.set(dest, task);
    try {
      return await task;
    } finally {
      if (urlInFlight.get(dest) === task) urlInFlight.delete(dest);
    }
  }

  async function avatarPathFor(
    mid: string,
    picturePath?: string | null,
  ): Promise<string | null> {
    const dest = join(avatarDir, `${mid}.jpg`);
    const hit = await existingImage(dest);
    if (hit) return hit;
    const url = profileUrl(picturePath);
    if (!url) return null;
    return await cacheUrl(url, dest);
  }

  function mediaDest(id: string, ext = "jpg") {
    return join(mediaDir, `${id}.${ext}`);
  }

  function fullDest(id: string, ext = "jpg") {
    return join(mediaDir, `${id}.full.${ext}`);
  }

  function thumbDest(id: string) {
    return join(mediaDir, `${id}.thumb.jpg`);
  }

  function parseImageHeaderDimensions(
    buf: Uint8Array,
  ): { w: number; h: number } | null {
    const len = buf.length;
    if (len < 12) return null;
    // PNG: 8-byte sig + IHDR chunk (width @ 16..20, height @ 20..24)
    if (
      len >= 24 && buf[0] === 0x89 && buf[1] === 0x50 && buf[2] === 0x4e &&
      buf[3] === 0x47
    ) {
      const view = new DataView(buf.buffer, buf.byteOffset, len);
      const w = view.getUint32(16, false);
      const h = view.getUint32(20, false);
      return w > 0 && h > 0 ? { w, h } : null;
    }
    // GIF: width @ 6..8 LE, height @ 8..10 LE
    if (buf[0] === 0x47 && buf[1] === 0x49 && buf[2] === 0x46) {
      const w = buf[6] | (buf[7] << 8);
      const h = buf[8] | (buf[9] << 8);
      return w > 0 && h > 0 ? { w, h } : null;
    }
    // WEBP: RIFF....WEBP
    if (
      len >= 30 && buf[0] === 0x52 && buf[1] === 0x49 && buf[2] === 0x46 &&
      buf[3] === 0x46 && buf[8] === 0x57 && buf[9] === 0x45 &&
      buf[10] === 0x42 && buf[11] === 0x50
    ) {
      const chunk = String.fromCharCode(buf[12], buf[13], buf[14], buf[15]);
      if (
        chunk === "VP8 " && buf[23] === 0x9d && buf[24] === 0x01 &&
        buf[25] === 0x2a
      ) {
        const w = (buf[26] | (buf[27] << 8)) & 0x3fff;
        const h = (buf[28] | (buf[29] << 8)) & 0x3fff;
        return w > 0 && h > 0 ? { w, h } : null;
      }
      if (chunk === "VP8L" && buf[20] === 0x2f && len >= 25) {
        const bits = buf[21] | (buf[22] << 8) | (buf[23] << 16) |
          (buf[24] << 24);
        const w = (bits & 0x3fff) + 1;
        const h = ((bits >> 14) & 0x3fff) + 1;
        return w > 0 && h > 0 ? { w, h } : null;
      }
      if (chunk === "VP8X" && len >= 30) {
        const w = 1 + (buf[24] | (buf[25] << 8) | (buf[26] << 16));
        const h = 1 + (buf[27] | (buf[28] << 8) | (buf[29] << 16));
        return w > 0 && h > 0 ? { w, h } : null;
      }
    }
    // JPEG: scan markers for SOF0/SOF1/SOF2
    if (buf[0] === 0xff && buf[1] === 0xd8) {
      let i = 2;
      while (i + 9 < len) {
        if (buf[i] !== 0xff) {
          i++;
          continue;
        }
        while (i < len && buf[i] === 0xff) i++;
        if (i >= len) break;
        const marker = buf[i++];
        if (marker === 0xd9 || marker === 0xda) break;
        if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd8)) continue;
        if (i + 2 > len) break;
        const segLen = (buf[i] << 8) | buf[i + 1];
        if (segLen < 2) break;
        if (
          marker === 0xc0 || marker === 0xc1 || marker === 0xc2 ||
          marker === 0xc3 || marker === 0xc5 || marker === 0xc6 ||
          marker === 0xc7 || marker === 0xc9 || marker === 0xca ||
          marker === 0xcb || marker === 0xcd || marker === 0xce ||
          marker === 0xcf
        ) {
          if (i + 7 > len) break;
          const h = (buf[i + 3] << 8) | buf[i + 4];
          const w = (buf[i + 5] << 8) | buf[i + 6];
          return w > 0 && h > 0 ? { w, h } : null;
        }
        i += segLen;
      }
    }
    return null;
  }

  async function imageDimensions(
    path: string,
  ): Promise<{ w: number; h: number } | null> {
    try {
      const file = await Deno.open(path, { read: true });
      try {
        const header = new Uint8Array(65536);
        const n = await file.read(header);
        if (n && n >= 12) {
          const parsed = parseImageHeaderDimensions(header.subarray(0, n));
          if (parsed) return parsed;
        }
      } finally {
        file.close();
      }
    } catch {
      /* fall through to ffprobe */
    }
    try {
      const p = new Deno.Command("ffprobe", {
        args: [
          "-v",
          "error",
          "-select_streams",
          "v:0",
          "-show_entries",
          "stream=width,height",
          "-of",
          "csv=s=x:p=0",
          path,
        ],
        stdout: "piped",
        stderr: "null",
      });
      const { success, stdout } = await p.output();
      if (!success) return null;
      const text = new TextDecoder().decode(stdout).trim();
      const [ws, hs] = text.split("x");
      const w = Number(ws);
      const h = Number(hs);
      if (!Number.isFinite(w) || !Number.isFinite(h) || w < 1 || h < 1) {
        return null;
      }
      return { w, h };
    } catch {
      return null;
    }
  }

  /** True when the file is a UI thumb / OBS preview, not a full original. */
  async function isPreviewOrThumbImage(path: string): Promise<boolean> {
    if (path.includes(".thumb.")) return true;
    // Explicit full originals are trusted even when the photo itself is small.
    if (path.includes(".full.")) return false;
    try {
      const st = await Deno.stat(path);
      if (st.size < 2_000) return true;
      if (st.size >= 400_000) return false;
    } catch {
      return true;
    }
    const dims = await imageDimensions(path);
    if (!dims) {
      try {
        const st = await Deno.stat(path);
        return st.size < THUMB_BYTES;
      } catch {
        return true;
      }
    }
    return Math.max(dims.w, dims.h) <= PREVIEW_MAX_EDGE;
  }

  async function existingFullImage(id: string): Promise<string | null> {
    for (const ext of ["jpg", "jpeg", "png", "webp", "gif"]) {
      const preferred = await existingImage(fullDest(id, ext));
      if (preferred) return preferred;
    }
    // Legacy slots may be polluted with OBS preview — filter those out.
    for (const ext of ["jpg", "jpeg", "png", "webp", "gif"]) {
      const p = await existingImage(mediaDest(id, ext));
      if (!p) continue;
      if (await isPreviewOrThumbImage(p)) continue;
      try {
        const dest = fullDest(id, ext === "jpeg" ? "jpg" : ext);
        await Deno.copyFile(p, dest);
        return dest;
      } catch {
        return p;
      }
    }
    return null;
  }

  async function writeFullImage(
    id: string,
    buf: Uint8Array,
    mimeOrExt?: string,
  ): Promise<string | null> {
    if (!isImageBytes(buf)) return null;
    const ext = (mimeOrExt || "").includes("png") || buf[0] === 0x89
      ? "png"
      : (mimeOrExt || "").includes("webp")
      ? "webp"
      : (mimeOrExt || "").includes("gif") ||
          (buf[0] === 0x47 && buf[1] === 0x49)
      ? "gif"
      : "jpg";
    return await writeImageFile(fullDest(id, ext), buf);
  }

  async function makeThumb(src: string, id: string): Promise<string | null> {
    const existingTask = thumbInFlight.get(id);
    if (existingTask) return await existingTask;
    const task = makeThumbInner(src, id);
    thumbInFlight.set(id, task);
    try {
      return await task;
    } finally {
      if (thumbInFlight.get(id) === task) thumbInFlight.delete(id);
    }
  }

  async function makeThumbInner(
    src: string,
    id: string,
  ): Promise<string | null> {
    const dest = thumbDest(id);
    const hit = await existingImage(dest);
    // If we have a full original written after an older OBS preview thumb, rebuild once.
    const srcIsFull = src.includes(".full.");
    if (hit && !srcIsFull) return hit;
    if (hit && srcIsFull) {
      try {
        const hs = await Deno.stat(hit);
        const ss = await Deno.stat(src);
        const hitMtime = Number(hs.mtime?.getTime?.() ?? 0);
        const srcMtime = Number(ss.mtime?.getTime?.() ?? 0);
        if (
          hs.size >= ss.size ||
          (srcMtime > 0 && hitMtime > 0 && srcMtime > hitMtime)
        ) {
          try {
            await Deno.remove(hit);
          } catch { /* ignore */ }
        } else {
          return hit;
        }
      } catch { /* recreate below */ }
    }
    if (!(await isImageFile(src))) return null;
    try {
      const st = await Deno.stat(src);
      if (st.size > 0 && st.size < THUMB_BYTES) {
        const dims = await imageDimensions(src);
        if (dims && Math.max(dims.w, dims.h) <= THUMB_MAX) return src;
      }
    } catch {
      return null;
    }
    const tmp = `${dest}.tmp-${Date.now()}-${
      Math.random().toString(16).slice(2)
    }.jpg`;
    try {
      const p = new Deno.Command("ffmpeg", {
        args: [
          "-y",
          "-v",
          "error",
          "-i",
          src,
          "-vf",
          `scale=${THUMB_MAX}:${THUMB_MAX}:force_original_aspect_ratio=decrease`,
          "-frames:v",
          "1",
          "-q:v",
          "4",
          tmp,
        ],
        stdout: "null",
        stderr: "null",
      });
      const { success } = await p.output();
      if (success && await existingFile(tmp)) {
        await Deno.rename(tmp, dest);
        return dest;
      }
      try {
        await Deno.remove(tmp);
      } catch { /* ignore */ }
    } catch (e) {
      try {
        await Deno.remove(tmp);
      } catch { /* ignore */ }
      console.error("[makeThumb]", id, e);
    }
    return null;
  }

  /** Prefer a small thumb for UI; keep original on disk for cache. */
  async function uiMediaPath(
    id: string,
    original: string | null,
  ): Promise<string | null> {
    if (!original) return null;
    const thumb = await makeThumb(original, id);
    return thumb || original;
  }

  async function isValidAudioFile(path: string | null): Promise<boolean> {
    if (!path) return false;
    try {
      const st = await Deno.stat(path);
      // Corrupt/empty AAC shells from killed ffmpeg / failed OBS are ~44 bytes.
      if (st.size < 1024) return false;
      const mtimeMs = Number(st.mtime?.getTime?.() ?? 0);
      const cached = validAudioCache.get(path);
      if (cached && cached.size === st.size && cached.mtimeMs === mtimeMs) {
        return true;
      }
      const p = new Deno.Command("ffprobe", {
        args: [
          "-v",
          "error",
          "-show_entries",
          "format=duration",
          "-of",
          "csv=p=0",
          path,
        ],
        stdout: "piped",
        stderr: "null",
      }).spawn();
      const out = await p.output();
      if (!out.success) return false;
      const dur = Number(new TextDecoder().decode(out.stdout).trim());
      if (Number.isFinite(dur) && dur > 0) {
        validAudioCache.set(path, { size: st.size, mtimeMs });
        return true;
      }
      return false;
    } catch {
      return false;
    }
  }

  async function downloadAudioBytes(
    messageId: string,
    chatMid: string,
  ): Promise<
    {
      buf: Uint8Array;
      mime: string;
    } | null
  > {
    // Prefer TalkMessage.getData (E2EE-aware).
    const got = await refetchMessageData(chatMid, messageId, {
      allowNonImage: true,
    });
    if (got && got.buf.length >= 1024) return got;
    const client = runtime.getClient();
    if (!client) return null;
    try {
      const file = await client.base.obs.downloadMessageData({
        messageId,
        isPreview: false,
        isSquare: false,
      });
      const buf = new Uint8Array(await file.arrayBuffer());
      if (buf.length >= 1024) {
        return { buf, mime: file.type || "audio/mp4" };
      }
    } catch (e) {
      console.error("[audio obs]", messageId, e);
    }
    return got && got.buf.length > 0 ? got : null;
  }

  return {
    existingFile,
    isImageBytes,
    isImageFile,
    existingImage,
    writeImageFile,
    cacheUrl,
    avatarPathFor,
    mediaDest,
    fullDest,
    thumbDest,
    imageDimensions,
    isPreviewOrThumbImage,
    existingFullImage,
    writeFullImage,
    makeThumb,
    uiMediaPath,
    isValidAudioFile,
    downloadAudioBytes,
  };
}
