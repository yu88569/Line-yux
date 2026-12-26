import { contactDisplayName, picturePathOf } from "./contacts.ts";

export const CONTACTS_CACHE_VERSION = 4;
export const CHAT_CACHE_VERSION = 2;

export type ContactInfo = {
  name: string;
  picturePath: string | null;
  kind: string;
  muted: boolean;
};

export type ChatRow = {
  mid: string;
  name: string;
  kind: string;
  avatarPath: string | null;
  picturePath?: string | null;
  lastActivity: number;
  unread: number;
  preview: string;
  muted?: boolean;
};

export type ChatCache = {
  version?: number;
  at: number;
  chats: ChatRow[];
};

type ContactMetadata = {
  displayName?: string;
  displayNameOverridden?: string;
  picturePath?: string;
  pictureStatus?: string;
  type?: string | number;
  capableBuddy?: boolean;
  attributes?: number;
  notificationDisabled?: boolean;
};

const CONTACT_ATTRIBUTE_CAPABLE_BUDDY = 32;

export function isOfficialAccountContact(contact: ContactMetadata): boolean {
  if (contact.capableBuddy === true) return true;
  if (
    typeof contact.attributes === "number" &&
    (contact.attributes & CONTACT_ATTRIBUTE_CAPABLE_BUDDY) !== 0
  ) {
    return true;
  }
  const type = String(contact.type ?? "");
  return type === "8" || /BOT/i.test(type);
}

export function fallbackKindForMid(mid: string): string {
  if (mid.startsWith("c") || mid.startsWith("r")) return "group";
  if (mid.startsWith("m")) return "openchat";
  if (mid.startsWith("b")) return "bot";
  return "dm";
}

export function isOfficialAccountMid(
  mid: string,
  contactIndex?: ReadonlyMap<string, ContactInfo>,
): boolean {
  return mid.startsWith("b") || contactIndex?.get(mid)?.kind === "bot";
}

type ChatMetadata = {
  chatName?: string;
  picturePath?: string;
  notificationDisabled?: boolean;
};

export type IdentityRuntime = {
  contactIndex: Map<string, ContactInfo>;
  getTalk: () => {
    getContact: (options: { mid: string }) => Promise<ContactMetadata>;
    getChat: (options: {
      chatMid: string;
      withMembers: boolean;
      withInvitees: boolean;
    }) => Promise<ChatMetadata>;
  } | null;
  saveContacts: () => Promise<void>;
};

export type SenderPictureRuntime = {
  contactIndex: Map<string, ContactInfo>;
  senderPictureCache: Map<string, string | null>;
  getTalk: () => {
    getContact: (options: { mid: string }) => Promise<ContactMetadata>;
  } | null;
  maxCacheSize?: number;
};

export type ContactSyncRuntime = IdentityRuntime & {
  senderPictureCache: Map<string, string | null>;
  clearSenderName?: (mid: string) => void;
  getChatCache: () => ChatCache | null;
  saveChatCache: (cache: ChatCache) => Promise<void>;
  existingAvatar: (mid: string) => Promise<string | null>;
  hydrateAvatars: (chats: ChatRow[]) => Promise<void>;
  emitEvent: (event: string, payload?: Record<string, unknown>) => void;
};

export type ContactRenameRuntime = ContactSyncRuntime & {
  getReqseq: () => Promise<number>;
  updateContactSetting: (args: {
    reqSeq: number;
    mid: string;
    flag: "CONTACT_SETTING_DISPLAY_NAME_OVERRIDE";
    value: string;
  }) => Promise<unknown>;
};

function contactInfoFromMetadata(
  mid: string,
  contact: ContactMetadata,
  fallbackKind: string,
): ContactInfo {
  return {
    name: contactDisplayName(contact, mid),
    picturePath: picturePathOf(contact),
    kind: isOfficialAccountContact(contact) ? "bot" : fallbackKind,
    muted: !!contact.notificationDisabled,
  };
}

export function chatInfo(mid: string, chat: ChatMetadata): ContactInfo {
  return {
    name: chat.chatName || mid,
    picturePath: picturePathOf(chat),
    kind: "group",
    muted: !!chat.notificationDisabled,
  };
}

export async function resolveContactInfo(
  mid: string,
  runtime: IdentityRuntime,
): Promise<ContactInfo> {
  const cached = runtime.contactIndex.get(mid);
  if (cached?.name && cached.name !== mid) return cached;
  const group = mid.startsWith("c") || mid.startsWith("r");
  const fallback = cached ?? {
    name: mid,
    picturePath: null,
    kind: fallbackKindForMid(mid),
    muted: false,
  };
  const talk = runtime.getTalk();
  if (!talk) return fallback;
  try {
    const contact = group ? null : await talk.getContact({ mid });
    const info = contact
      ? contactInfoFromMetadata(mid, contact, fallback.kind)
      : chatInfo(
        mid,
        await talk.getChat({
          chatMid: mid,
          withMembers: false,
          withInvitees: false,
        }),
      );
    runtime.contactIndex.set(mid, info);
    await runtime.saveContacts();
    return info;
  } catch {
    return fallback;
  }
}

export async function resolveSenderPicture(
  mid: string,
  runtime: SenderPictureRuntime,
): Promise<{ picturePath: string | null }> {
  const known = runtime.contactIndex.get(mid);
  if (known) return { picturePath: known.picturePath };
  if (runtime.senderPictureCache.has(mid)) {
    return { picturePath: runtime.senderPictureCache.get(mid) ?? null };
  }
  const talk = runtime.getTalk();
  if (!talk) return { picturePath: null };
  try {
    const contact = await talk.getContact({ mid });
    const picturePath = picturePathOf(contact);
    const maxCacheSize = runtime.maxCacheSize ?? 2048;
    if (runtime.senderPictureCache.size >= maxCacheSize) {
      const oldest = runtime.senderPictureCache.keys().next().value;
      if (oldest !== undefined) runtime.senderPictureCache.delete(oldest);
    }
    runtime.senderPictureCache.set(mid, picturePath);
    return { picturePath };
  } catch {
    return { picturePath: null };
  }
}

export function pruneUserContacts(
  contactIndex: Map<string, ContactInfo>,
  authoritativeUserMids: ReadonlySet<string>,
): number {
  let removed = 0;
  for (const mid of [...contactIndex.keys()]) {
    if (mid.startsWith("u") && !authoritativeUserMids.has(mid)) {
      contactIndex.delete(mid);
      removed++;
    }
  }
  return removed;
}

function applyContactInfoToRow(row: ChatRow, info: ContactInfo) {
  row.name = info.name || row.name;
  row.kind = info.kind || row.kind;
  row.picturePath = info.picturePath ?? row.picturePath ?? null;
  row.muted = info.muted;
}

export async function handleProfileUpdate(
  mid: string,
  runtime: ContactSyncRuntime,
): Promise<void> {
  if (!mid || !mid.startsWith("u")) return;
  runtime.senderPictureCache.delete(mid);
  runtime.clearSenderName?.(mid);
  const knownContact = runtime.contactIndex.has(mid);
  const chatCache = runtime.getChatCache();
  const row = chatCache?.chats.find((x) => x.mid === mid) ?? null;
  if (!knownContact && !row) return;

  const talk = runtime.getTalk();
  if (!talk) return;
  let contact: ContactMetadata;
  try {
    contact = await talk.getContact({ mid });
  } catch {
    return;
  }

  const info = contactInfoFromMetadata(
    mid,
    contact,
    runtime.contactIndex.get(mid)?.kind ?? row?.kind ?? "dm",
  );
  if (knownContact) {
    runtime.contactIndex.set(mid, info);
    await runtime.saveContacts();
  }
  if (row && chatCache) {
    applyContactInfoToRow(row, info);
    chatCache.version = CHAT_CACHE_VERSION;
    chatCache.at = Date.now();
    await runtime.saveChatCache(chatCache);
    runtime.emitEvent("chat_upsert", { chat: row, created: false });
    if (row.picturePath && !row.avatarPath) {
      void runtime.hydrateAvatars([row]);
    }
  }
}

export async function handleContactAdded(
  mid: string,
  runtime: ContactSyncRuntime,
): Promise<void> {
  if (!mid || !mid.startsWith("u")) return;
  const info = await resolveContactInfo(mid, runtime);
  const chatCache = runtime.getChatCache();
  if (!chatCache) return;

  let row = chatCache.chats.find((x) => x.mid === mid);
  const created = !row;
  if (!row) {
    row = {
      mid,
      name: info.name,
      kind: info.kind,
      picturePath: info.picturePath,
      avatarPath: await runtime.existingAvatar(mid),
      lastActivity: 0,
      unread: 0,
      preview: "",
      muted: info.muted,
    };
    chatCache.chats = [...chatCache.chats, row];
  } else {
    applyContactInfoToRow(row, info);
  }
  chatCache.version = CHAT_CACHE_VERSION;
  chatCache.at = Date.now();
  await runtime.saveChatCache(chatCache);
  runtime.emitEvent("chat_upsert", { chat: row, created });
  if (row.picturePath && !row.avatarPath) {
    void runtime.hydrateAvatars([row]);
  }
}

export async function renameContact(
  mid: string,
  rawName: string,
  runtime: ContactRenameRuntime,
): Promise<{ mid: string; name: string; overridden: string }> {
  if (!mid || !mid.startsWith("u")) {
    throw new Error("rename_dm_only");
  }
  const trimmed = rawName.trim();
  await runtime.updateContactSetting({
    reqSeq: await runtime.getReqseq(),
    mid,
    flag: "CONTACT_SETTING_DISPLAY_NAME_OVERRIDE",
    value: trimmed,
  });

  const existing = runtime.contactIndex.get(mid);
  const chatCache = runtime.getChatCache();
  const row = chatCache?.chats.find((c) => c.mid === mid) ?? null;
  const fallbackKind = existing?.kind ?? row?.kind ?? "dm";

  let info: ContactInfo;
  if (trimmed) {
    info = {
      name: trimmed,
      picturePath: existing?.picturePath ?? row?.picturePath ?? null,
      kind: fallbackKind,
      muted: existing?.muted ?? row?.muted ?? false,
    };
  } else {
    let fetched: ContactInfo | null = null;
    const talk = runtime.getTalk();
    if (talk) {
      try {
        const contact = await talk.getContact({ mid });
        fetched = contactInfoFromMetadata(
          mid,
          { ...contact, displayNameOverridden: "" },
          fallbackKind,
        );
      } catch {
        // Fall back to existing contact info or mid if lookup fails.
      }
    }
    info = fetched ?? {
      name: existing?.name || mid,
      picturePath: existing?.picturePath ?? row?.picturePath ?? null,
      kind: fallbackKind,
      muted: existing?.muted ?? row?.muted ?? false,
    };
  }

  runtime.contactIndex.set(mid, info);
  await runtime.saveContacts();
  runtime.clearSenderName?.(mid);

  if (row && chatCache) {
    row.name = info.name;
    chatCache.version = CHAT_CACHE_VERSION;
    chatCache.at = Date.now();
    await runtime.saveChatCache(chatCache);
    runtime.emitEvent("chat_upsert", { chat: row, created: false });
  }

  return { mid, name: info.name, overridden: trimmed };
}
