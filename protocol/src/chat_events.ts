import type { ContactInfo } from "./chat_identity.ts";
import { contactDisplayName } from "./contacts.ts";

type Json = Record<string, unknown>;

export const CHAT_EVENT_METADATA_VERSION = 1;

export type ChatEventKind =
  | "member_joined"
  | "member_left"
  | "member_invited"
  | "announcement"
  | "album_renamed"
  | "unknown";

export type ChatEventInfo = {
  kind: ChatEventKind;
  locKey: string;
  actorMid: string;
  actorName: string;
  targetMids: string[];
  targetNames: string[];
  oldName: string;
  newName: string;
};

const MID_RE = /^[ucr][0-9a-f]{32}$/;

function isMid(value: string): boolean {
  return MID_RE.test(value);
}

function splitMidList(raw: string): string[] {
  return raw
    .replaceAll("\u001f", ",")
    .split(",")
    .map((part) => part.trim())
    .filter((part) => isMid(part));
}

function kindForLocKey(locKey: string): ChatEventKind {
  switch (locKey) {
    case "C_MJ":
      return "member_joined";
    case "C_ML":
      return "member_left";
    case "C_GI":
      return "member_invited";
    case "C_MA":
      return "announcement";
    case "BB":
      return "album_renamed";
    default:
      return "unknown";
  }
}

export function parseChatEvent(
  meta: Record<string, string | undefined> | null | undefined,
  from: unknown,
  contentType: string,
): ChatEventInfo | null {
  if (contentType !== "CHATEVENT") return null;
  const locKey = String(meta?.LOC_KEY ?? "").trim();
  const rawArgs = typeof meta?.LOC_ARGS === "string" ? meta.LOC_ARGS : "";
  const args = rawArgs ? rawArgs.split("\u001e") : [];
  const kind = kindForLocKey(locKey);
  const fromMid = typeof from === "string" && isMid(from) ? from : "";

  if (kind === "album_renamed") {
    return {
      kind,
      locKey,
      actorMid: fromMid,
      actorName: "",
      targetMids: [],
      targetNames: [],
      oldName: (args[0] ?? "").trim(),
      newName: (args[1] ?? "").trim(),
    };
  }

  const arg0 = (args[0] ?? "").trim();
  const actorMid = isMid(arg0) ? arg0 : fromMid;
  const targetMids = kind === "member_invited" && args[1]
    ? splitMidList(args[1])
    : [];

  return {
    kind,
    locKey,
    actorMid,
    actorName: "",
    targetMids,
    targetNames: [],
    oldName: "",
    newName: "",
  };
}

export function chatEventPayload(
  raw: {
    contentMetadata?: Record<string, string | undefined>;
    from?: unknown;
  },
  contentType: string,
) {
  return {
    chatEvent: parseChatEvent(raw.contentMetadata, raw.from, contentType),
    chatEventMetadataVersion: contentType === "CHATEVENT"
      ? CHAT_EVENT_METADATA_VERSION
      : null,
  };
}

export function needsChatEventMetadataRefresh(
  messages: Json[],
): boolean {
  return messages.some((m) =>
    m.contentType === "CHATEVENT" &&
    m.chatEventMetadataVersion !== CHAT_EVENT_METADATA_VERSION
  );
}

export function isStaleChatEventPreview(preview: string): boolean {
  return preview.includes("[CHATEVENT]");
}

export function formatChatEventText(
  event: Partial<ChatEventInfo> | null | undefined,
  th: boolean,
): string {
  const actor = String(event?.actorName ?? "").trim();
  const targets = Array.isArray(event?.targetNames)
    ? event.targetNames.map((n) => String(n).trim()).filter(Boolean).join(", ")
    : "";
  const newName = String(event?.newName ?? "").trim();

  switch (event?.kind) {
    case "member_joined":
      if (actor) return th ? `${actor} เข้าร่วมกลุ่ม` : `${actor} joined the group`;
      return th ? "มีสมาชิกเข้าร่วมกลุ่ม" : "A member joined the group";
    case "member_left":
      if (actor) return th ? `${actor} ออกจากกลุ่ม` : `${actor} left the group`;
      return th ? "มีสมาชิกออกจากกลุ่ม" : "A member left the group";
    case "member_invited":
      if (actor && targets) {
        return th
          ? `${actor} เชิญ ${targets} เข้าร่วมกลุ่ม`
          : `${actor} invited ${targets} to the group`;
      }
      if (actor) {
        return th
          ? `${actor} เชิญสมาชิกเข้าร่วมกลุ่ม`
          : `${actor} invited member(s) to the group`;
      }
      if (targets) {
        return th
          ? `เชิญ ${targets} เข้าร่วมกลุ่ม`
          : `${targets} invited to the group`;
      }
      return th ? "มีการเชิญสมาชิกเข้าร่วมกลุ่ม" : "A member was invited to the group";
    case "announcement":
      if (actor) {
        return th ? `${actor} ปักหมุดประกาศ` : `${actor} posted an announcement`;
      }
      return th ? "มีประกาศใหม่ในแชท" : "New chat announcement";
    case "album_renamed":
      if (actor && newName) {
        return th
          ? `${actor} เปลี่ยนชื่ออัลบั้มเป็น "${newName}"`
          : `${actor} renamed the album to "${newName}"`;
      }
      if (newName) {
        return th
          ? `เปลี่ยนชื่ออัลบั้มเป็น "${newName}"`
          : `Album renamed to "${newName}"`;
      }
      return th ? "เปลี่ยนชื่ออัลบั้ม" : "Album renamed";
    default:
      return th ? "เหตุการณ์ในแชท" : "Chat event";
  }
}

export type ChatEventNameRuntime = {
  contactIndex: Map<string, ContactInfo>;
  senderNameCache: Map<string, string>;
  getContacts?: (
    mids: string[],
  ) => Promise<
    Array<
      { mid?: string; displayName?: string; displayNameOverridden?: string }
    >
  >;
  maxCacheSize?: number;
};

function cacheName(
  cache: Map<string, string>,
  mid: string,
  name: string,
  maxCacheSize = 2048,
) {
  if (cache.size >= maxCacheSize && !cache.has(mid)) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(mid, name);
}

function knownName(mid: string, runtime: ChatEventNameRuntime): string {
  const contact = runtime.contactIndex.get(mid);
  if (contact?.name && contact.name !== mid) return contact.name;
  return runtime.senderNameCache.get(mid) ?? "";
}

export async function hydrateChatEventNames(
  messages: Json[],
  runtime: ChatEventNameRuntime,
  th: boolean,
): Promise<void> {
  const missing = new Set<string>();
  const events: Array<{ msg: Json; event: ChatEventInfo }> = [];

  for (const msg of messages) {
    if (msg.contentType !== "CHATEVENT") continue;
    const raw = msg.chatEvent;
    if (!raw || typeof raw !== "object") continue;
    const event = raw as ChatEventInfo;
    events.push({ msg, event });

    if (
      event.actorMid && !event.actorName && !knownName(event.actorMid, runtime)
    ) {
      if (!runtime.senderNameCache.has(event.actorMid)) {
        missing.add(event.actorMid);
      }
    }
    if (Array.isArray(event.targetMids)) {
      const hasNames = Array.isArray(event.targetNames) &&
        event.targetNames.length === event.targetMids.length &&
        event.targetNames.every(Boolean);
      if (!hasNames) {
        for (const mid of event.targetMids) {
          if (
            mid && !knownName(mid, runtime) && !runtime.senderNameCache.has(mid)
          ) {
            missing.add(mid);
          }
        }
      }
    }
  }

  if (missing.size > 0 && runtime.getContacts) {
    const mids = [...missing];
    const resolved = new Set<string>();
    try {
      const contacts = await runtime.getContacts(mids);
      for (const c of contacts ?? []) {
        const mid = String(c?.mid ?? "");
        const name = contactDisplayName(c, "");
        if (mid && name) {
          cacheName(runtime.senderNameCache, mid, name, runtime.maxCacheSize);
          resolved.add(mid);
        }
      }
    } catch {
      // Deleted/unreachable accounts stay unresolved and use localized fallbacks.
    }
    for (const mid of mids) {
      if (!resolved.has(mid)) {
        cacheName(runtime.senderNameCache, mid, "", runtime.maxCacheSize);
      }
    }
  }

  for (const { msg, event } of events) {
    const actorName = event.actorName ||
      (event.actorMid ? knownName(event.actorMid, runtime) : "");
    const targetNames = Array.isArray(event.targetMids)
      ? event.targetMids
        .map((mid, i) => event.targetNames?.[i] || knownName(mid, runtime))
        .filter(Boolean)
      : [];
    const nextEvent: ChatEventInfo = { ...event, actorName, targetNames };
    msg.chatEvent = nextEvent;
    msg.text = formatChatEventText(nextEvent, th);
  }
}
