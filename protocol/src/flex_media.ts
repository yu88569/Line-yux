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
  resolveDns?: (host: string, recordType: "A" | "AAAA") => Promise<string[]>;
  inFlight?: Map<string, Promise<string | null>>;
  maxBytes?: number;
  timeoutMs?: number;
  allowUrl?: (url: string) => boolean;
};

const MIN_IMAGE_BYTES = 33;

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

function expandIpv6(ip: string): number[] | null {
  const normalized = ip.toLowerCase().split("%")[0];
  let work = normalized;
  const lastColon = work.lastIndexOf(":");
  if (lastColon >= 0 && work.slice(lastColon + 1).includes(".")) {
    const v4Parts = work.slice(lastColon + 1).split(".");
    if (v4Parts.length !== 4) return null;
    const nums = v4Parts.map((p) => Number(p));
    if (nums.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return null;
    const hi = ((nums[0] << 8) | nums[1]).toString(16);
    const lo = ((nums[2] << 8) | nums[3]).toString(16);
    work = `${work.slice(0, lastColon + 1)}${hi}:${lo}`;
  }
  const halves = work.split("::");
  if (halves.length > 2) return null;
  const left = halves[0] ? halves[0].split(":") : [];
  const right = halves.length === 2 && halves[1] ? halves[1].split(":") : [];
  const missing = 8 - (left.length + right.length);
  if (halves.length === 1 && missing !== 0) return null;
  if (halves.length === 2 && missing < 1) return null;
  const groups = [
    ...left,
    ...Array.from({ length: Math.max(0, missing) }, () => "0"),
    ...right,
  ];
  if (groups.length !== 8) return null;
  const words: number[] = [];
  for (const g of groups) {
    if (!/^[0-9a-f]{1,4}$/.test(g)) return null;
    words.push(parseInt(g, 16));
  }
  return words;
}

export function isDisallowedIpv6(ip: string): boolean {
  const words = expandIpv6(ip);
  if (!words) return true;
  const allZeroPrefix = words.slice(0, 7).every((w) => w === 0);
  // :: (unspecified) and ::1 (loopback)
  if (allZeroPrefix && (words[7] === 0 || words[7] === 1)) return true;
  // IPv4-mapped ::ffff:0:0/96
  if (
    words[0] === 0 && words[1] === 0 && words[2] === 0 &&
    words[3] === 0 && words[4] === 0 && words[5] === 0xffff
  ) {
    const a = words[6] >> 8;
    const b = words[6] & 0xff;
    const c = words[7] >> 8;
    const d = words[7] & 0xff;
    return isDisallowedIpv4(`${a}.${b}.${c}.${d}`);
  }
  const first = words[0];
  // fc00::/7 (ULA), fe80::/10 (link-local), fec0::/10 (site-local), ff00::/8 (multicast)
  if ((first & 0xfe00) === 0xfc00) return true;
  if ((first & 0xffc0) === 0xfe80) return true;
  if ((first & 0xffc0) === 0xfec0) return true;
  if ((first & 0xff00) === 0xff00) return true;
  return false;
}

export function isAllowedFlexImageUrl(raw: string): boolean {
  if (/[\t\r\n\\]/.test(raw)) return false;
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  if (url.protocol !== "https:") return false;
  if (url.username !== "" || url.password !== "") return false;
  if (url.port !== "" && url.port !== "443") return false;

  const host = url.hostname.toLowerCase().replace(/\.+$/, "");
  if (!host || !host.includes(".")) return false;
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

  const rawMatch = /^https:\/\/([^/?#:]+)/i.exec(raw.trim());
  if (rawMatch) {
    const rawHost = rawMatch[1].toLowerCase().replace(/\.+$/, "");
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

async function resolvePublicHost(
  rawUrl: string,
  resolveDns: (host: string, recordType: "A" | "AAAA") => Promise<string[]>,
): Promise<boolean> {
  let host: string;
  try {
    host = new URL(rawUrl).hostname.toLowerCase().replace(/\.+$/, "");
  } catch {
    return false;
  }
  if (isNumericOrEncodedIpParts(host.split("."))) {
    return !isDisallowedIpv4(host);
  }
  const [v4, v6] = await Promise.all([
    resolveDns(host, "A").catch(() => [] as string[]),
    resolveDns(host, "AAAA").catch(() => [] as string[]),
  ]);
  if (v4.length === 0 && v6.length === 0) return false;
  for (const ip of v4) {
    if (isDisallowedIpv4(ip)) return false;
  }
  for (const ip of v6) {
    if (isDisallowedIpv6(ip)) return false;
  }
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
  const resolveDns = runtime.resolveDns ??
    ((host: string, recordType: "A" | "AAAA") =>
      Deno.resolveDns(host, recordType));
  const maxBytes = runtime.maxBytes ?? DEFAULT_MAX_BYTES;
  const timeoutMs = runtime.timeoutMs ?? DEFAULT_TIMEOUT_MS;

  const task = (async (): Promise<string | null> => {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    try {
      let currentUrl = url;
      let res: Response | null = null;
      for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
        if (!(await resolvePublicHost(currentUrl, resolveDns))) {
          return null;
        }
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
      if (!buf || buf.byteLength < MIN_IMAGE_BYTES) return null;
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
