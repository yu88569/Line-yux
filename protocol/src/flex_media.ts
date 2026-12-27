import { join } from "@std/path";

const DEFAULT_MAX_BYTES = 10 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 15_000;
const MAX_REDIRECTS = 3;
const MAX_WALK_DEPTH = 32;
const REDIRECT_STATUSES = new Set([301, 302, 303, 307, 308]);
const textEncoder = new TextEncoder();

export type FlexImageCacheRuntime = {
  existingImage: (path: string) => Promise<string | null>;
  writeImageFile: (dest: string, buf: Uint8Array) => Promise<string | null>;
  fetchFn?: typeof fetch;
  inFlight?: Map<string, Promise<string | null>>;
  maxBytes?: number;
  timeoutMs?: number;
  allowUrl?: (url: string) => boolean;
};

function extractRawHost(raw: string): string | null {
  const match = /^https:\/\/([^/?#]+)/i.exec(raw.trim());
  if (!match) return null;
  let authority = match[1];
  const at = authority.lastIndexOf("@");
  if (at >= 0) authority = authority.slice(at + 1);
  if (authority.startsWith("[")) return authority;
  const colon = authority.indexOf(":");
  if (colon >= 0) authority = authority.slice(0, colon);
  return authority.toLowerCase().replace(/\.+$/, "");
}

function isNumericOrEncodedIpParts(parts: string[]): boolean {
  return parts.length > 0 &&
    parts.every((part) => /^(?:0x[0-9a-f]+|\d+)$/i.test(part));
}

function isDisallowedIpv4(host: string): boolean {
  const parts = host.split(".");
  if (!isNumericOrEncodedIpParts(parts)) return false;
  if (parts.length !== 4) return true;
  const octets: number[] = [];
  for (const part of parts) {
    if (part.length > 1 && (part.startsWith("0") || /^0x/i.test(part))) {
      return true;
    }
    const n = Number(part);
    if (!Number.isInteger(n) || n < 0 || n > 255) return true;
    octets.push(n);
  }
  const [a, b] = octets;
  return (
    a === 0 ||
    a === 10 ||
    a === 127 ||
    (a === 169 && b === 254) ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) ||
    (a === 100 && b >= 64 && b <= 127) ||
    a >= 224
  );
}

export function isAllowedFlexImageUrl(raw: string): boolean {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  if (url.protocol !== "https:") return false;

  const host = url.hostname.toLowerCase().replace(/\.+$/, "");
  if (!host) return false;
  if (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host.endsWith(".local") ||
    host.endsWith(".internal")
  ) {
    return false;
  }
  if (host.includes(":") || host.startsWith("[") || host.endsWith("]")) {
    return false;
  }

  const rawHost = extractRawHost(raw);
  if (rawHost) {
    if (
      rawHost.includes(":") || rawHost.startsWith("[") || rawHost.endsWith("]")
    ) {
      return false;
    }
    const rawParts = rawHost.split(".");
    if (isNumericOrEncodedIpParts(rawParts)) {
      if (rawParts.length !== 4) return false;
      for (const part of rawParts) {
        if (part.length > 1 && (part.startsWith("0") || /^0x/i.test(part))) {
          return false;
        }
      }
    }
  }

  if (isDisallowedIpv4(host)) return false;
  return true;
}

export function extractFlexImageUrls(
  contents: unknown,
  maxUrls = 40,
): string[] {
  if (!contents || maxUrls <= 0) return [];
  const urls: string[] = [];
  const seen = new Set<string>();

  const walk = (node: unknown, depth: number): void => {
    if (!node || depth > MAX_WALK_DEPTH || urls.length >= maxUrls) return;
    if (Array.isArray(node)) {
      for (const item of node) {
        if (urls.length >= maxUrls) return;
        walk(item, depth + 1);
      }
      return;
    }
    if (typeof node !== "object") return;
    const obj = node as Record<string, unknown>;
    if (
      (obj.type === "image" || obj.type === "icon") &&
      typeof obj.url === "string" &&
      isAllowedFlexImageUrl(obj.url) &&
      !seen.has(obj.url)
    ) {
      seen.add(obj.url);
      urls.push(obj.url);
      if (urls.length >= maxUrls) return;
    }
    for (const value of Object.values(obj)) {
      if (urls.length >= maxUrls) return;
      walk(value, depth + 1);
    }
  };

  walk(contents, 0);
  return urls;
}

export async function flexImageCachePath(
  mediaDir: string,
  url: string,
): Promise<string> {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    textEncoder.encode(url),
  );
  const bytes = new Uint8Array(digest);
  let hex = "";
  for (const byte of bytes) {
    hex += byte.toString(16).padStart(2, "0");
  }
  return join(mediaDir, `flex-${hex.slice(0, 32)}.img`);
}

async function cancelBody(res: Response): Promise<void> {
  try {
    await res.body?.cancel();
  } catch {
    /* ignore */
  }
}

function isAllowedContentType(raw: string | null): boolean {
  if (!raw) return true;
  const mediaType = raw.split(";")[0].trim().toLowerCase();
  if (!mediaType) return true;
  return mediaType.startsWith("image/") || mediaType.includes("octet-stream");
}

async function readBoundedBody(
  res: Response,
  maxBytes: number,
): Promise<Uint8Array | null> {
  if (!res.body) {
    const buf = new Uint8Array(await res.arrayBuffer());
    return buf.byteLength <= maxBytes ? buf : null;
  }
  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value || value.byteLength === 0) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel();
        return null;
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  const combined = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    combined.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return combined;
}

export async function cacheFlexImage(
  url: string,
  mediaDir: string,
  runtime: FlexImageCacheRuntime,
): Promise<string | null> {
  const allowUrl = runtime.allowUrl ?? isAllowedFlexImageUrl;
  if (!allowUrl(url)) return null;

  const dest = await flexImageCachePath(mediaDir, url);
  const hit = await runtime.existingImage(dest);
  if (hit) return hit;

  const existingTask = runtime.inFlight?.get(dest);
  if (existingTask) return await existingTask;

  const fetchFn = runtime.fetchFn ?? fetch;
  const maxBytes = runtime.maxBytes ?? DEFAULT_MAX_BYTES;
  const timeoutMs = runtime.timeoutMs ?? DEFAULT_TIMEOUT_MS;

  const task = (async (): Promise<string | null> => {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    try {
      let currentUrl = url;
      let res: Response | null = null;
      for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
        res = await fetchFn(currentUrl, {
          redirect: "manual",
          signal: controller.signal,
        });
        if (REDIRECT_STATUSES.has(res.status)) {
          const location = res.headers.get("location");
          await cancelBody(res);
          if (!location || hop === MAX_REDIRECTS) {
            return null;
          }
          let nextUrl: string;
          try {
            nextUrl = new URL(location, currentUrl).toString();
          } catch {
            return null;
          }
          if (!allowUrl(nextUrl)) {
            return null;
          }
          currentUrl = nextUrl;
          continue;
        }
        break;
      }

      if (!res || !res.ok) {
        if (res) await cancelBody(res);
        return null;
      }

      if (!isAllowedContentType(res.headers.get("content-type"))) {
        await cancelBody(res);
        return null;
      }

      const contentLengthHeader = res.headers.get("content-length");
      if (contentLengthHeader !== null) {
        const contentLength = Number(contentLengthHeader);
        if (Number.isFinite(contentLength) && contentLength > maxBytes) {
          await cancelBody(res);
          return null;
        }
      }

      const buf = await readBoundedBody(res, maxBytes);
      if (!buf) return null;
      return await runtime.writeImageFile(dest, buf);
    } catch (e) {
      console.error("[cacheFlexImage]", url, e);
      return null;
    } finally {
      clearTimeout(timer);
    }
  })();

  runtime.inFlight?.set(dest, task);
  try {
    return await task;
  } finally {
    if (runtime.inFlight?.get(dest) === task) {
      runtime.inFlight.delete(dest);
    }
  }
}
