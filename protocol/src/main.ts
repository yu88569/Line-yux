import { historyCursor } from "./history.ts";
import { FLEX_METADATA_VERSION } from "./message_view.ts";
import { reactMessage, summarizeReactions } from "./reactions.ts";
import { locationPayload } from "./locations.ts";
import {
  chatEventPayload,
  formatChatEventText,
  hydrateChatEventNames,
  isStaleChatEventPreview,
} from "./chat_events.ts";
import { patchMessageDecryption } from "./message_decryption.ts";
import { incomingReply } from "./replies.ts";
/**
 * LINE protocol sidecar for line-gtk.
 * NDJSON over stdin/stdout. Heavy I/O is cached + async so GTK stays snappy.
 */

import { Client, TalkMessage } from "@evex/linejs";
import { loginWithAuthToken } from "./line_login.ts";
import { fromFileUrl, join } from "@std/path";
import {
  atomicWriteJson,
  CachedFileStorage,
  ensurePrivateDir,
} from "./storage.ts";
import { AuthStore, LineDevice } from "./auth.ts";
import { CachePolicy, FOREVER_MS, policyFor } from "./cache_policy.ts";
import { contactDisplayName, picturePathOf, profileUrl } from "./contacts.ts";
import { coerceI64, messageChatMid, normalizeRaw } from "./messages.ts";
import {
  attachmentName,
  FILE_METADATA_VERSION,
  resolveFileMetadata,
} from "./file_metadata.ts";
import * as calls from "./calls.ts";
import { loadCallDeviceId } from "./call_identity.ts";
import { createOutgoingMedia } from "./outgoing_media.ts";
import { createMediaCache } from "./media_cache.ts";
import { cacheFlexImage, extractFlexImageUrls } from "./flex_media.ts";
import { createStickerService } from "./stickers.ts";
import { resolveSenderAvatar } from "./sender_avatar.ts";
import { createCommandService } from "./commands.ts";
import {
  CHAT_CACHE_VERSION,
  type ChatCache,
  type ChatRow,
  type ContactInfo,
  CONTACTS_CACHE_VERSION,
  handleContactAdded,
  handleProfileUpdate,
  isOfficialAccountContact,
  isOfficialAccountMid,
  pruneUserContacts,
  renameContact,
  resolveContactInfo as resolveIdentity,
  resolveSenderPicture,
} from "./chat_identity.ts";
import { createListener } from "./listener.ts";
import { createMessageView } from "./message_view.ts";
import {
  bindAuthTokenPersistence,
  classifySessionError,
  errorSummary,
  restoreSessionWithRetry,
} from "./session_recovery.ts";

import {
  ALBUM_METADATA_VERSION,
  albumService,
  extractAlbum,
} from "./albums.ts";
import { handleNoteCommand } from "./notes.ts";

type Json = Record<string, unknown>;

const dataDir = Deno.env.get("LINE_GTK_DATA") ??
  join(Deno.env.get("HOME") ?? ".", ".local", "share", "line-gtk");
const cacheDir = join(dataDir, "cache");
const avatarDir = join(cacheDir, "avatars");
const mediaDir = join(cacheDir, "media");
const stickerDir = join(cacheDir, "stickers");
const msgDiskDir = join(cacheDir, "messages");
await Promise.all([
  ensurePrivateDir(dataDir),
  ensurePrivateDir(avatarDir),
  ensurePrivateDir(mediaDir),
  ensurePrivateDir(stickerDir),
  ensurePrivateDir(msgDiskDir),
]);

const storagePath = join(dataDir, "linejs-storage.json");
const authStore = new AuthStore(dataDir);
/** Docs: reliable PLANET audio needs ANDROID / ANDROIDSECONDARY, not DESKTOPWIN. */
const LINE_DEVICE = (Deno.env.get("LINE_DEVICE")?.trim() ||
  "ANDROIDSECONDARY") as LineDevice;
const LINE_VERSION = Deno.env.get("LINE_VERSION")?.trim() || "26.6.2";
// LINE's standard HTTPS route can still work during a LEGY /enc outage.
const lineLegy = {
  encrypted: Deno.env.get("LINE_GTK_LEGY_HTTPS_ONLY") === "1" ? false : "auto",
} as const;
const chatCachePath = join(cacheDir, "chats.json");
const contactCachePath = join(cacheDir, "contacts.json");

let cacheRetention = (Deno.env.get("LINE_GTK_CACHE_RETENTION") || "smart")
  .toLowerCase();
let cachePolicyState = policyFor(cacheRetention);
let cachePolicyCheckedAt = 0;

async function refreshCachePolicy() {
  if (Date.now() - cachePolicyCheckedAt < 3_000) return cachePolicyState;
  cachePolicyCheckedAt = Date.now();
  try {
    const raw = JSON.parse(
      await Deno.readTextFile(join(dataDir, "settings.json")),
    );
    const next = String(raw.cache_retention || cacheRetention || "smart")
      .toLowerCase();
    if (next !== cacheRetention) {
      cacheRetention = next;
      cachePolicyState = policyFor(next);
      console.error(`[cache] retention → ${next}`);
    }
  } catch {
    /* keep current */
  }
  return cachePolicyState;
}

function cachePolicy(): CachePolicy {
  return cachePolicyState;
}
const AVATAR_CONCURRENCY = 3;
const MEDIA_CONCURRENCY = 3;
const PREVIEW_CONCURRENCY = 2;
const PREVIEW_TOP = 28;
const MEDIA_FIRST_BATCH = 5;
const THUMB_MAX = 440;
const THUMB_BYTES = 220_000;
/** Treat cached images at or below this as LINE previews, not full originals. */
const PREVIEW_MAX_EDGE = 512;

const _err = console.error.bind(console);
let passwordLoginActive = false;
console.error = (...args: unknown[]) => {
  if (!passwordLoginActive) _err(...args);
};
for (const level of ["log", "info", "debug", "warn"] as const) {
  console[level] = (...args: unknown[]) => {
    if (!passwordLoginActive) _err(`[linejs:${level}]`, ...args);
  };
}

const textEnc = new TextEncoder();
/** False after GTK closes the sidecar pipe (logout / quit / restart). */
let stdoutAlive = true;

function emit(obj: Json) {
  if (!stdoutAlive) return;
  try {
    Deno.stdout.writeSync(textEnc.encode(`${JSON.stringify(obj)}\n`));
  } catch (e) {
    const code = (e as { code?: string })?.code;
    const msg = e instanceof Error ? e.message : String(e);
    if (code === "EPIPE" || msg.includes("Broken pipe")) {
      stdoutAlive = false;
      return;
    }
    throw e;
  }
}
function emitEvent(event: string, payload: Json = {}) {
  emit({ event, ...payload });
}
function ok(id: number | string | null, result: unknown = {}) {
  emit({ id, ok: true, result });
}
function fail(id: number | string | null, error: string) {
  emit({ id, ok: false, error });
}

// linejs listen() async loops can reject without a caller catch (e.g. logged-out token or noop timeout).
let authDead = false;
globalThis.addEventListener("unhandledrejection", (ev) => {
  const reason = (ev as PromiseRejectionEvent).reason;
  const msg = errorSummary(reason);
  const classified = classifySessionError(reason, "runtime");
  if (classified.kind === "revoked") {
    ev.preventDefault();
    if (authDead) return;
    authDead = true;
    cancelBootRestore();
    cancelBackgroundWork();
    activateClient(null);
    console.error("[auth] session ended:", msg);
    void clearAuth();
    emitEvent("session_failed", { error: msg, reason: "revoked" });
    return;
  }
  if (classified.kind === "transient") {
    ev.preventDefault();
    console.warn("[unhandledrejection:transient]", msg);
    return;
  }
  console.error("[unhandledrejection]", msg);
});

let client: Client | null = null;
let listening = false;
let callDeviceId: Promise<string> | undefined;
let disposeTokenPersistence: (() => void) | null = null;
let bootRestoreController: AbortController | null = null;

function cancelBootRestore() {
  bootRestoreController?.abort();
  bootRestoreController = null;
}

function activateClient(next: Client | null, device: LineDevice = LINE_DEVICE) {
  disposeTokenPersistence?.();
  disposeTokenPersistence = null;
  if (client !== next) {
    listener.stop();
    rawMessageBatchCache.clear();
  }
  client = next;
  if (next) {
    disposeTokenPersistence = bindAuthTokenPersistence(next, {
      initialToken: next.authToken,
      isActive: () => client === next && !authDead,
      save: (token) => saveAuth(token, device),
      onError: (error) =>
        console.error("[auth] save refreshed token failed:", error),
    });
  }
}

calls.configureCallRuntime({
  getClient: () => client,
  loadAuthDevice,
  getIncomingIdentity: async () => {
    const details = client?.base.deviceDetails;
    if (!details) throw new Error("not_logged_in");
    callDeviceId ??= loadCallDeviceId(dataDir);
    return {
      deviceId: await callDeviceId,
      userAgent: {
        osName: details.systemName,
        osVersion: details.systemVersion,
        deviceName: "LINE GTK",
        appReleaseInfo: [
          details.device,
          details.appVersion,
          details.systemName,
          details.systemVersion,
        ].join("\t"),
      },
    };
  },
  emitEvent,
  ok,
  fail,
});

const mediaCache = createMediaCache({
  getClient: () => client,
  avatarDir,
  mediaDir,
  thumbMax: THUMB_MAX,
  thumbBytes: THUMB_BYTES,
  previewMaxEdge: PREVIEW_MAX_EDGE,
  refetchMessageData,
});
const {
  existingFile,
  isImageBytes,
  existingImage,
  writeImageFile,
  cacheUrl,
  avatarPathFor,
  mediaDest,
  fullDest,
  thumbDest,
  isPreviewOrThumbImage,
  existingFullImage,
  writeFullImage,
  uiMediaPath,
  isValidAudioFile,
  downloadAudioBytes,
} = mediaCache;

const stickers = createStickerService({
  getClient: () => client,
  dataDir,
  stickerDir,
  refreshCachePolicy,
  cachePolicy,
  cacheUrl,
  existingImage,
  sentMessagePayload,
  invalidateMessages: (chatMid) => msgCache.delete(chatMid),
  invalidateChats: () => {
    chatCache = null;
  },
  touchChatPreviewFromMessage,
  ok,
  fail,
});

const messageView = createMessageView({
  normType,
  existingFullImage,
  existingImage,
  mediaDest,
  thumbDest,
  isValidAudioFile,
  uiMediaPath,
  isStickerAnimMissing: (stickerId) => stickers.isAnimationMissing(stickerId),
  resolveChatEventNames: (messages, th) => resolveChatEventNames(messages, th),
  stickerDir,
  mediaDir,
});
const { previewLang, previewLine, extractFlex, forUiMessages } = messageView;

const outgoingMedia = createOutgoingMedia({
  getClient: () => client,
  mediaDir,
  mediaDest,
  fullDest,
  thumbDest,
  existingFile,
  existingImage,
  isImageBytes,
  writeImageFile,
  writeFullImage,
  refetchMessageData,
  uiMediaPath,
  isPreviewOrThumbImage,
  getBoxCursor: (chatMid) => boxCursor.get(chatMid),
  isMineFrom,
  normType,
  getCachedMessages: (chatMid) => msgCache.get(chatMid)?.messages,
  isOfficialAccount: (chatMid) => isOfficialAccountMid(chatMid, contactIndex),
  updateDownloadedFile: async (chatMid, messageId, file) => {
    const messages = msgCache.get(chatMid)?.messages ??
      await loadDiskMessages(chatMid);
    const message = messages?.find((m) => String(m.id) === messageId);
    if (!messages || !message || normType(message.contentType) !== "FILE") {
      return;
    }
    Object.assign(message, file);
    message.fileMetadataVersion = FILE_METADATA_VERSION;
    if (file.fileName) message.text = file.fileName;
    msgCache.set(chatMid, { at: Date.now(), messages });
    await saveDiskMessages(chatMid, messages);
  },
  invalidateMessages: (chatMid) => msgCache.delete(chatMid),
  invalidateChats: () => {
    chatCache = null;
  },
  sentMessagePayload,
  touchChatPreviewFromMessage,
  emitEvent,
  ok,
  fail,
});

let chatCache: ChatCache | null = null;
const msgCache = new Map<string, { at: number; messages: Json[] }>();
const inFlight = new Map<string, Promise<unknown>>();
const flexImageInFlight = new Map<string, Promise<string | null>>();
const contactIndex = new Map<string, ContactInfo>();
const senderPictureCache = new Map<string, string | null>();
const senderNameCache = new Map<string, string>();

async function resolveChatEventNames(messages: Json[], th = previewLang().th) {
  await hydrateChatEventNames(
    messages,
    {
      contactIndex,
      senderNameCache,
      getContacts: client
        ? (mids) => client!.base.talk.getContacts({ mids })
        : undefined,
    },
    th,
  );
}
const mediaEpoch = new Map<string, number>();
type BoxCursor = {
  messageId: bigint | number;
  deliveredTime: bigint | number;
};
const boxCursor = new Map<string, BoxCursor>();

async function saveChatCache(cache: ChatCache) {
  cache.version = CHAT_CACHE_VERSION;
  await atomicWriteJson(chatCachePath, cache);
}

const listener = createListener({
  getClient: () => client,
  getMyMid: myMid,
  onChatRead: async (chatMid) => {
    if (!chatCache) return;
    const row = chatCache.chats.find((x) => x.mid === chatMid);
    if (!row || row.unread === 0) return;
    row.unread = 0;
    try {
      await saveChatCache(chatCache);
    } catch (error) {
      console.error("[chat-read-cache]", chatMid, error);
    }
  },
  onTransportStalled: () => {
    console.error("[listen] PUSH transport stalled; restarting sidecar");
    Deno.exit(1);
  },
  setListening: (next) => {
    listening = next;
  },
  invalidateMessages: (chatMid) => {
    if (chatMid) msgCache.delete(chatMid);
    else msgCache.clear();
  },
  summarizeTalkMessage,
  storeBoxCursor,
  upsertChatFromMessage,
  hydrateLiveMedia,
  onContactAdded: (mid) => handleContactAdded(mid, contactSyncRuntime),
  onProfileUpdated: async (mid) => {
    await handleProfileUpdate(mid, contactSyncRuntime);
    if (mid.startsWith("u") && contactIndex.has(mid)) {
      const friends = await buildFriendsList();
      emitEvent("friends_updated", { friends, count: friends.length });
    }
  },
  emitEvent,
});

const commands = createCommandService({
  getClient: () => client,
  setClient: (next, device) => activateClient(next, device ?? LINE_DEVICE),
  cancelBootRestore,
  isListening: () => listening,
  setAuthDead: (dead) => {
    authDead = dead;
  },
  getChatCache: () => chatCache,
  setChatCache: (cache) => {
    chatCache = cache;
  },
  msgCache,
  contactIndex,
  boxCursor,
  avatarDir,
  chatCachePath,
  storagePath,
  lineDevice: LINE_DEVICE,
  lineVersion: LINE_VERSION,
  lineLegy,
  refreshCachePolicy,
  cachePolicy,
  dedupe,
  storeBoxCursor,
  existingFile,
  loadDiskContacts,
  saveDiskContacts,
  refreshContactIndex,
  hydrateAvatars,
  hydratePreviews,
  bumpMediaEpoch,
  rememberRawMessages,
  loadDiskMessages,
  saveDiskMessages,
  forUiMessages,
  hydrateMedia,
  summarizeTalkMessage,
  summarizeRawMessage: (raw, opts) =>
    summarizeRawMessage(
      raw as Parameters<typeof summarizeRawMessage>[0],
      opts,
    ),
  saveAuth,
  loadAuth,
  loadAuthDevice,
  clearAuth,
  myProfilePayload,
  patchE2eeGuards,
  startListen: listener.start,
  sentMessagePayload,
  touchChatPreviewFromMessage,
  emitEvent,
  ok,
  fail,
  reportPasswordLoginFailure: (diagnostic) => {
    _err("[login_password]", JSON.stringify(diagnostic));
  },
});

function storeBoxCursor(
  mid: string,
  last?: { messageId?: unknown; deliveredTime?: unknown } | null,
) {
  if (last?.messageId == null || last?.deliveredTime == null) return;
  try {
    boxCursor.set(mid, {
      messageId: coerceI64(last.messageId),
      deliveredTime: coerceI64(last.deliveredTime),
    });
  } catch (e) {
    console.error("[boxCursor]", mid, e);
  }
}

function bumpMediaEpoch(chatMid: string): number {
  const n = (mediaEpoch.get(chatMid) ?? 0) + 1;
  mediaEpoch.set(chatMid, n);
  return n;
}

/** Bumped to cancel hydrateMedia / hydratePreviews after logout / token kick. */
let workGen = 0;
function cancelBackgroundWork() {
  disposeTokenPersistence?.();
  disposeTokenPersistence = null;
  listener.stop();
  workGen++;
  void calls.shutdownCalls();
  for (const mid of [...mediaEpoch.keys()]) {
    bumpMediaEpoch(mid);
  }
}

function normType(t: unknown): string {
  if (typeof t === "number") {
    // Matches @evex/linejs-types ContentType enum.
    const map: Record<number, string> = {
      0: "NONE",
      1: "IMAGE",
      2: "VIDEO",
      3: "AUDIO",
      4: "HTML",
      5: "PDF",
      6: "CALL",
      7: "STICKER",
      8: "PRESENCE",
      9: "GIFT",
      10: "GROUPBOARD",
      11: "APPLINK",
      12: "LINK",
      13: "CONTACT",
      14: "FILE",
      15: "LOCATION",
      16: "POSTNOTIFICATION",
      17: "RICH",
      18: "CHATEVENT",
      19: "MUSIC",
      20: "PAYMENT",
      21: "EXTIMAGE",
      22: "FLEX",
    };
    return map[t] ?? String(t);
  }
  return String(t ?? "NONE").toUpperCase();
}

async function fromRawTalkSafe(raw: unknown): Promise<TalkMessage> {
  const normalized = normalizeRaw(raw as Record<string, unknown>);
  return await TalkMessage.fromRawTalk(
    normalized as unknown as Parameters<typeof TalkMessage.fromRawTalk>[0],
    client!,
  );
}

function patchE2eeGuards() {
  if (!client) return;
  patchMessageDecryption(client.base.e2ee);
}

const RAW_BATCH_TTL_MS = 20_000;
const RAW_BATCH_MAX_CHATS = 5;
const rawMessageBatchCache = new Map<
  string,
  { at: number; messages: unknown[] }
>();

function rememberRawMessages(chatMid: string, messages: unknown[]) {
  if (!chatMid || !messages.length) return;
  rawMessageBatchCache.delete(chatMid);
  rawMessageBatchCache.set(chatMid, { at: Date.now(), messages });
  while (rawMessageBatchCache.size > RAW_BATCH_MAX_CHATS) {
    const oldestKey = rawMessageBatchCache.keys().next().value;
    if (!oldestKey) break;
    rawMessageBatchCache.delete(oldestKey);
  }
}

async function refetchMessageData(
  chatMid: string,
  messageId: string,
  opts: { allowNonImage?: boolean } = {},
): Promise<{ buf: Uint8Array; mime: string; fileName: string | null } | null> {
  if (!client) return null;
  const cachedBatch = rawMessageBatchCache.get(chatMid);
  let raw = cachedBatch && Date.now() - cachedBatch.at < RAW_BATCH_TTL_MS
    ? cachedBatch.messages.find((m) =>
      String((m as { id?: unknown })?.id) === messageId
    )
    : undefined;

  if (!raw) {
    let cursor = boxCursor.get(chatMid);
    if (!cursor) {
      try {
        await dedupe("boxes", async () => {
          const boxes = await client!.base.talk.getMessageBoxes({
            messageBoxListRequest: {},
          });
          for (const box of boxes.messageBoxes ?? []) {
            storeBoxCursor(String(box.id ?? ""), box.lastDeliveredMessageId);
          }
        });
        cursor = boxCursor.get(chatMid);
      } catch {
        return null;
      }
    }
    if (!cursor) return null;
    try {
      const messages = await dedupe(`rawBatch:${chatMid}`, async () => {
        const fetched = await client!.base.talk
          .getPreviousMessagesV2WithRequest(
            {
              request: {
                messageBoxId: chatMid,
                endMessageId: {
                  messageId: cursor!.messageId,
                  deliveredTime: cursor!.deliveredTime,
                },
                messagesCount: 100,
              },
            },
          );
        rememberRawMessages(chatMid, fetched);
        return fetched;
      });
      raw = messages.find((m) => String(m.id) === messageId);
    } catch (e) {
      console.error("[refetchMessageData]", messageId, e);
      return null;
    }
  }
  if (!raw) return null;
  try {
    const tm = await fromRawTalkSafe(raw);
    const blob = await tm.getData(false);
    const buf = new Uint8Array(await blob.arrayBuffer());
    if (!opts.allowNonImage && !isImageBytes(buf)) return null;
    const rawMsg = raw as {
      contentType?: unknown;
      contentMetadata?: Record<string, string>;
      text?: string;
      chunks?: Uint8Array[];
    };
    const metadata = normType(rawMsg.contentType) === "FILE"
      ? await resolveFileMetadata({
        metadata: rawMsg.contentMetadata ?? {},
        text: rawMsg.text,
        chunks: rawMsg.chunks,
        decryptEnvelope: () =>
          client!.base.e2ee.decryptE2EEDataMessage(
            raw as Parameters<
              NonNullable<
                typeof client
              >["base"]["e2ee"]["decryptE2EEDataMessage"]
            >[0],
          ),
      })
      : { fileName: null };
    return {
      buf,
      mime: blob.type || "application/octet-stream",
      fileName: attachmentName(blob instanceof File ? blob.name : null) ||
        metadata.fileName,
    };
  } catch (e) {
    console.error("[refetchMessageData]", messageId, e);
    return null;
  }
}

function dedupe<T>(key: string, fn: () => Promise<T>): Promise<T> {
  const existing = inFlight.get(key);
  if (existing) return existing as Promise<T>;
  const p = fn().finally(() => inFlight.delete(key));
  inFlight.set(key, p);
  return p;
}

async function mapPool<T, R>(
  items: T[],
  concurrency: number,
  worker: (item: T, i: number) => Promise<R>,
): Promise<R[]> {
  const out = new Array<R>(items.length);
  let next = 0;
  async function run() {
    while (next < items.length) {
      const i = next++;
      out[i] = await worker(items[i], i);
    }
  }
  await Promise.all(
    Array.from(
      { length: Math.min(concurrency, Math.max(items.length, 1)) },
      () => run(),
    ),
  );
  return out;
}

async function saveAuth(token: string, device = LINE_DEVICE) {
  await authStore.save(token, device);
}
async function loadAuth(): Promise<string | null> {
  return await authStore.loadToken();
}
async function loadAuthDevice(): Promise<LineDevice> {
  return await authStore.loadDevice();
}
async function clearAuth() {
  await authStore.clear();
}

function myMid(): string {
  try {
    return client?.base?.profile?.mid ?? "";
  } catch {
    return "";
  }
}

/** Prefer raw mid compare — TalkMessage.isMyMessage crashes if client was cleared. */
function isMineFrom(from: unknown): boolean {
  const mid = myMid();
  const f = String(from ?? "");
  return !!mid && !!f && f === mid;
}

async function myProfilePayload(profile: {
  mid: string;
  displayName?: string;
  statusMessage?: string;
}) {
  let picturePath = picturePathOf(
    profile as unknown as Record<string, unknown>,
  );
  if (!picturePath) {
    picturePath = contactIndex.get(profile.mid)?.picturePath ?? null;
  }
  const pictureUrl = profileUrl(picturePath);
  let avatarPath: string | null = null;
  try {
    avatarPath = await avatarPathFor(profile.mid, picturePath);
  } catch (e) {
    console.error("[myProfile avatar]", e);
  }
  if (avatarPath) {
    emitEvent("avatar_ready", { mid: profile.mid, avatarPath });
  }
  return {
    mid: profile.mid,
    displayName: profile.displayName ?? "",
    statusMessage: profile.statusMessage ?? "",
    picturePath,
    avatarPath,
    pictureUrl,
  };
}

async function loadDiskContacts() {
  if (contactIndex.size > 0) return;
  try {
    const raw = JSON.parse(await Deno.readTextFile(contactCachePath));
    if (raw?.version !== CONTACTS_CACHE_VERSION || !raw?.contacts) return;
    for (
      const [mid, c] of Object.entries(
        raw.contacts as Record<string, {
          name: string;
          picturePath: string | null;
          kind?: string;
          muted?: boolean;
        }>,
      )
    ) {
      contactIndex.set(mid, {
        name: c.name,
        picturePath: c.picturePath ?? null,
        kind: c.kind || "dm",
        muted: !!c.muted,
      });
    }
    const at = Number(raw.at || 0);
    if (Number.isFinite(at) && at > 0) contactsAt = at;
  } catch { /* miss */ }
}

async function saveDiskContacts() {
  const contacts: Record<
    string,
    { name: string; picturePath: string | null; kind: string; muted: boolean }
  > = {};
  for (const [mid, c] of contactIndex) contacts[mid] = c;
  try {
    await atomicWriteJson(contactCachePath, {
      version: CONTACTS_CACHE_VERSION,
      at: Date.now(),
      contacts,
    });
  } catch (error) {
    console.error("[contacts-cache]", error);
  }
}

async function loadDiskMessages(chatMid: string): Promise<Json[] | null> {
  try {
    await refreshCachePolicy();
    const raw = JSON.parse(
      await Deno.readTextFile(join(msgDiskDir, `${chatMid}.json`)),
    );
    if (Date.now() - Number(raw.at || 0) > cachePolicy().diskMsg) return null;
    if (Array.isArray(raw.messages)) return raw.messages as Json[];
  } catch { /* miss */ }
  return null;
}

async function saveDiskMessages(chatMid: string, messages: Json[]) {
  try {
    await atomicWriteJson(join(msgDiskDir, `${chatMid}.json`), {
      at: Date.now(),
      messages,
    });
  } catch (error) {
    console.error("[messages-cache]", chatMid, error);
  }
}

let contactsAt = 0;

async function refreshContactIndex(
  force = false,
  knownBoxUserMids?: string[],
) {
  if (!client) return;
  if (
    !force &&
    Date.now() - contactsAt < cachePolicy().contactsRefresh &&
    contactIndex.size > 0
  ) {
    return;
  }
  await dedupe("refresh_contacts", async () => {
    if (!client) return;
    if (
      !force &&
      Date.now() - contactsAt < cachePolicy().contactsRefresh &&
      contactIndex.size > 0
    ) {
      return;
    }
    const ids: string[] = await client.base.talk.getAllContactIds({});
    const idSet = new Set(ids);
    // Include open message boxes so bots/OA resolve even if not in the friend list.
    let boxesLoaded = false;
    if (knownBoxUserMids && knownBoxUserMids.length > 0) {
      for (const mid of knownBoxUserMids) {
        if (mid.startsWith("u") && !idSet.has(mid)) {
          idSet.add(mid);
          ids.push(mid);
        }
      }
      boxesLoaded = true;
    } else {
      try {
        const boxes = await client.base.talk.getMessageBoxes({
          messageBoxListRequest: {},
        });
        for (const box of boxes.messageBoxes ?? []) {
          const mid = String(box.id ?? "");
          if (mid.startsWith("u") && !idSet.has(mid)) {
            idSet.add(mid);
            ids.push(mid);
          }
        }
        boxesLoaded = true;
      } catch { /* ignore */ }
    }

    // Chunk to avoid huge thrift payloads; fetch chunks with bounded concurrency.
    const chunk = 40;
    const slices: string[][] = [];
    for (let i = 0; i < ids.length; i += chunk) {
      slices.push(ids.slice(i, i + chunk));
    }
    await mapPool(slices, 3, async (slice) => {
      if (!client) return;
      try {
        const contacts = await client.base.talk.getContacts({ mids: slice });
        for (const c of contacts ?? []) {
          const mid = String(c.mid ?? "");
          if (!mid) continue;
          const kind = isOfficialAccountContact(
              c as {
                type?: string | number;
                capableBuddy?: boolean;
                attributes?: number;
              },
            )
            ? "bot"
            : "dm";
          contactIndex.set(mid, {
            name: contactDisplayName(c, mid),
            picturePath: picturePathOf({
              picturePath: c.picturePath,
              pictureStatus: c.pictureStatus,
            }),
            kind,
            muted: !!(c as { notificationDisabled?: boolean })
              .notificationDisabled,
          });
        }
      } catch (e) {
        console.error("[contacts chunk]", e);
        await mapPool(slice, 4, async (mid) => {
          if (!client) return;
          try {
            const c = await client.base.talk.getContact({ mid });
            contactIndex.set(mid, {
              name: contactDisplayName(c, mid),
              picturePath: picturePathOf({
                picturePath: c.picturePath,
                pictureStatus: c.pictureStatus,
              }),
              kind: isOfficialAccountContact(
                  c as {
                    type?: string | number;
                    capableBuddy?: boolean;
                    attributes?: number;
                  },
                )
                ? "bot"
                : "dm",
              muted: !!(c as { notificationDisabled?: boolean })
                .notificationDisabled,
            });
          } catch {
            /* bot/OA without contact entry */
          }
        });
      }
    });
    if (boxesLoaded) {
      pruneUserContacts(contactIndex, idSet);
    }
    contactsAt = Date.now();
    await saveDiskContacts();
  });
}

async function summarizeTalkMessage(
  tm: TalkMessage,
  opts: { withMedia?: boolean; resolveChatEventNames?: boolean } = {},
): Promise<Json> {
  const withMedia = opts.withMedia === true;
  const raw = tm.raw as {
    id?: string | number;
    from?: string;
    to?: string;
    createdTime?: number | string | bigint;
    contentType?: string | number;
    contentMetadata?: Record<string, string>;
    location?: unknown;
    chunks?: unknown[];
    relatedMessageId?: string;
    messageRelationType?: string | number;
    reactions?: Array<
      {
        fromUserMid?: string;
        reactionType?: { predefinedReactionType?: string | number };
      }
    >;
  };
  const reactions = summarizeReactions(raw.reactions);
  const contentType = normType(raw.contentType);
  const meta = raw.contentMetadata ?? {};
  let text = tm.text || meta.ALT_TEXT || meta.STKTXT || "";
  let imagePath: string | null = null;
  let imageUrl: string | null = meta.PREVIEW_URL || meta.DOWNLOAD_URL || null;
  const id = String(raw.id ?? "");
  const stkId = meta.STKID || "";
  const stkPkg = meta.STKPKGID || "";

  if (contentType === "AUDIO") {
    text = text || "Voice message";
    const duration = meta.DURATION || meta.AUDLEN || "";
    let audioPath: string | null = null;
    if (withMedia) {
      const candidates = [
        mediaDest(id, "m4a"),
        mediaDest(id, "mp3"),
        mediaDest(id, "aac"),
        mediaDest(id, "ogg"),
      ];
      for (const p of candidates) {
        if (await isValidAudioFile(p)) {
          audioPath = p;
          break;
        }
        try {
          await Deno.remove(p);
        } catch { /* ignore */ }
      }
      if (!audioPath) {
        try {
          const blob = await tm.getData(false);
          const buf = new Uint8Array(await blob.arrayBuffer());
          if (buf.length >= 1024) {
            const mime = blob.type || "";
            const ext = mime.includes("mpeg") || mime.includes("mp3")
              ? "mp3"
              : mime.includes("aac")
              ? "aac"
              : mime.includes("ogg")
              ? "ogg"
              : "m4a";
            const dest = mediaDest(id, ext);
            await Deno.writeFile(dest, buf);
            if (await isValidAudioFile(dest)) audioPath = dest;
            else {
              try {
                await Deno.remove(dest);
              } catch { /* ignore */ }
            }
          }
        } catch (e) {
          console.error("[audio]", id, e);
        }
      }
    }
    const flex = null;
    return {
      reply: incomingReply(
        raw,
        messageChatMid({ ...raw, mine: isMineFrom(raw.from) }),
      ),
      id,
      reactions,
      text: duration
        ? `Voice message (${Math.round(Number(duration) / 1000)}s)`
        : text,
      from: raw.from ?? "",
      to: raw.to ?? "",
      mine: isMineFrom(raw.from),
      createdTime: Number(raw.createdTime ?? 0),
      historyCursor: historyCursor(raw),
      contentType,
      imagePath: null,
      imageUrl: null,
      audioPath,
      fileName: null,
      filePath: audioPath,
      stickerId: null,
      flex,
      durationMs: duration ? Number(duration) : null,
      needsMedia: !audioPath,
    };
  }

  let fileName: string | null = meta.FILE_NAME || meta.FILENAME || null;
  let fileSize: number | null = null;
  let filePath: string | null = null;

  if (contentType === "IMAGE") {
    if (!text) text = "[Image]";
    if (withMedia) {
      const full = await existingFullImage(id);
      if (full) {
        filePath = full;
        imagePath = (await uiMediaPath(id, full)) || full;
      } else {
        try {
          // E2EE: getData ignores preview and returns decrypted original.
          const blob = await tm.getData(false);
          const buf = new Uint8Array(await blob.arrayBuffer());
          if (isImageBytes(buf)) {
            const ext = (blob.type || "").includes("png") || buf[0] === 0x89
              ? "png"
              : "jpg";
            filePath = await writeFullImage(id, buf, blob.type || ext);
            imagePath = (await uiMediaPath(id, filePath)) || filePath;
          }
          if (!filePath && imageUrl) {
            const cached = await cacheUrl(imageUrl, fullDest(id, "jpg"));
            filePath = cached;
            imagePath = (await uiMediaPath(id, filePath)) || filePath;
          }
        } catch (e) {
          console.error("[media image]", id, e);
          if (imageUrl) {
            filePath = await cacheUrl(imageUrl, fullDest(id, "jpg"));
            imagePath = (await uiMediaPath(id, filePath)) || filePath;
          }
        }
      }
      // UI can still show a prior thumb while full download is pending.
      if (!imagePath) {
        imagePath = await existingImage(thumbDest(id));
      }
    }
  } else if (contentType === "VIDEO") {
    if (!text) text = "[Video]";
    fileName = fileName || `${id}.mp4`;
    if (withMedia) {
      const vpath = await existingFile(mediaDest(id, "mp4"));
      if (vpath) filePath = vpath;
      const cached = await existingImage(thumbDest(id)) ||
        await existingImage(mediaDest(id)) ||
        await existingImage(mediaDest(id, "png"));
      if (cached) {
        imagePath = cached;
      } else {
        try {
          const blob = await tm.getData(false);
          const buf = new Uint8Array(await blob.arrayBuffer());
          imagePath = await outgoingMedia.materializeVideoPreview(id, buf);
          filePath = await existingFile(mediaDest(id, "mp4"));
        } catch (e) {
          console.error("[media video]", id, e);
        }
      }
    }
  } else if (contentType === "FILE") {
    const metadata = await resolveFileMetadata({
      metadata: meta,
      text,
      chunks: raw.chunks,
      decryptEnvelope: () => client!.base.e2ee.decryptE2EEDataMessage(tm.raw),
    });
    fileName = metadata.fileName;
    fileSize = metadata.fileSize;
    text = fileName || "[File]";
    if (withMedia) {
      try {
        for await (const ent of Deno.readDir(mediaDir)) {
          if (
            ent.isFile && ent.name.startsWith(`${id}.`) &&
            !ent.name.includes(".thumb.")
          ) {
            filePath = join(mediaDir, ent.name);
            break;
          }
        }
      } catch { /* ignore */ }
    }
  } else if (contentType === "STICKER") {
    text = text || "[Sticker]";
    if (stkId) {
      imageUrl = stickers.animationUrl(stkId);
      if (withMedia) {
        imagePath = await stickers.ensureImage(stkId);
      }
    }
  } else if (contentType === "FLEX") {
    text = text || meta.ALT_TEXT || "[Flex message]";
  } else if (contentType === "CHATEVENT") {
    text = "";
  } else if (!text) {
    text = contentType !== "NONE" ? `[${contentType}]` : "";
  }

  const flex = contentType === "FLEX" ? extractFlex(meta) : null;
  const chatEventFields = chatEventPayload(raw, contentType);
  if (contentType === "CHATEVENT") {
    text = formatChatEventText(chatEventFields.chatEvent, previewLang().th);
  }

  const summarized: Json = {
    reply: incomingReply(
      raw,
      messageChatMid({ ...raw, mine: isMineFrom(raw.from) }),
    ),
    id,
    reactions,
    text,
    from: raw.from ?? "",
    to: raw.to ?? "",
    mine: isMineFrom(raw.from),
    createdTime: Number(raw.createdTime ?? 0),
    historyCursor: historyCursor(raw),
    contentType,
    ...locationPayload(raw, contentType),
    ...chatEventFields,
    imagePath,
    imageUrl,
    audioPath: null,
    fileName,
    fileSize,
    fileMetadataVersion: contentType === "FILE" ? FILE_METADATA_VERSION : null,
    filePath,
    stickerId: stkId || null,
    stickerPackageId: stkPkg || null,
    flex,
    flexMetadataVersion: contentType === "FLEX" ? FLEX_METADATA_VERSION : null,
    album: extractAlbum(meta),
    albumMetadataVersion: contentType === "POSTNOTIFICATION"
      ? ALBUM_METADATA_VERSION
      : null,
    durationMs: meta.DURATION ? Number(meta.DURATION) : null,
    needsMedia: (contentType === "IMAGE" || contentType === "VIDEO" ||
        contentType === "STICKER")
      ? !imagePath
      : contentType === "AUDIO"
      ? true
      : contentType === "FLEX"
      ? (flex
        ? extractFlexImageUrls((flex as Json).contents).length > 0
        : false)
      : false,
  };
  if (
    contentType === "CHATEVENT" && opts.resolveChatEventNames !== false
  ) {
    await resolveChatEventNames([summarized], previewLang().th);
  }
  return summarized;
}

async function summarizeRawMessage(
  raw: Parameters<typeof TalkMessage.fromRawTalk>[0],
  opts?: { withMedia?: boolean; resolveChatEventNames?: boolean },
) {
  try {
    const tm = await fromRawTalkSafe(raw);
    return await summarizeTalkMessage(tm, opts);
  } catch (e) {
    console.error("[summarizeRawMessage]", e);
    const r = normalizeRaw(raw as unknown as Record<string, unknown>);
    const meta = (r.contentMetadata ?? {}) as Record<string, string>;
    const contentType = normType(r.contentType);
    let text = String(r.text ?? meta.ALT_TEXT ?? meta.STKTXT ?? "");
    if (!text) {
      if (contentType === "AUDIO") text = "Voice message";
      else if (contentType === "IMAGE") text = "[Image]";
      else if (contentType === "VIDEO") text = "[Video]";
      else if (contentType === "FILE") {
        text = meta.FILE_NAME || meta.FILENAME || "[File]";
      } else if (contentType === "STICKER") text = "[Sticker]";
      else if (contentType === "CHATEVENT") text = "";
      else if (contentType !== "NONE") text = `[${contentType}]`;
    }
    const chatEventFields = chatEventPayload(
      r as { contentMetadata?: Record<string, string>; from?: unknown },
      contentType,
    );
    if (contentType === "CHATEVENT") {
      text = formatChatEventText(chatEventFields.chatEvent, previewLang().th);
    }
    const flex = contentType === "FLEX" ? extractFlex(meta) : null;
    const summarized: Json = {
      reply: incomingReply(
        r,
        messageChatMid({ ...r, mine: isMineFrom(r.from) }),
      ),
      id: String(r.id ?? ""),
      reactions: summarizeReactions(r.reactions),
      text,
      from: String(r.from ?? ""),
      to: String(r.to ?? ""),
      mine: isMineFrom(r.from),
      createdTime: Number(r.createdTime ?? 0),
      historyCursor: historyCursor(r),
      contentType,
      ...locationPayload(r, contentType),
      ...chatEventFields,
      imagePath: null,
      imageUrl: meta.PREVIEW_URL || meta.DOWNLOAD_URL || null,
      audioPath: null,
      fileName: attachmentName(meta.FILE_NAME) ||
        attachmentName(meta.FILENAME) ||
        (contentType === "FILE" ? attachmentName(r.text) : null),
      fileSize: null,
      fileMetadataVersion: contentType === "FILE"
        ? FILE_METADATA_VERSION
        : null,
      filePath: null,
      stickerId: meta.STKID || null,
      stickerPackageId: meta.STKPKGID || null,
      flex,
      flexMetadataVersion: contentType === "FLEX"
        ? FLEX_METADATA_VERSION
        : null,
      album: extractAlbum(meta),
      albumMetadataVersion: contentType === "POSTNOTIFICATION"
        ? ALBUM_METADATA_VERSION
        : null,
      durationMs: meta.DURATION ? Number(meta.DURATION) : null,
      needsMedia: contentType === "IMAGE" || contentType === "VIDEO" ||
        contentType === "STICKER" || contentType === "AUDIO" ||
        (contentType === "FLEX" &&
          (flex
            ? extractFlexImageUrls((flex as Json).contents).length > 0
            : false)),
    };
    if (
      contentType === "CHATEVENT" && opts?.resolveChatEventNames !== false
    ) {
      await resolveChatEventNames([summarized], previewLang().th);
    }
    return summarized;
  }
}

async function hydrateMedia(
  messages: Json[],
  chatMid: string,
  opts: { isolated?: boolean } = {},
) {
  if (!client || !stdoutAlive) return;
  // Live listen hydrates must not bump the chat epoch — a concurrent fetch would
  // cancel the download and leave the bubble stuck until restart.
  const isolated = !!opts.isolated;
  const epoch = isolated ? -1 : bumpMediaEpoch(chatMid);
  const epochOk = () => isolated || mediaEpoch.get(chatMid) === epoch;
  const gen = workGen;
  const pending = messages
    .filter((m) => m.needsMedia && m.id)
    .slice()
    .reverse(); // newest first
  if (!pending.length) return;

  const first = pending.slice(0, MEDIA_FIRST_BATCH);
  const rest = pending.slice(MEDIA_FIRST_BATCH);

  const failOne = (id: string) => {
    if (!stdoutAlive || workGen !== gen) return;
    if (!epochOk()) return;
    emitEvent("media_failed", { chatMid, messageId: id });
  };

  const work = async (m: Json) => {
    if (!client || !stdoutAlive || workGen !== gen) return;
    if (!epochOk()) return;
    try {
      const id = String(m.id);
      const ct = normType(m.contentType);
      let path: string | null = null;

      if (ct === "STICKER") {
        const stkId = String(m.stickerId || "");
        if (!stkId) {
          failOne(id);
          return;
        }
        if (!epochOk()) return;
        path = await stickers.ensureImage(stkId);
        if (path) {
          m.imagePath = path;
          m.needsMedia = false;
          const cached = msgCache.get(chatMid);
          if (cached) {
            const row = cached.messages.find((x) => String(x.id) === id);
            if (row) {
              row.imagePath = path;
              row.needsMedia = false;
            }
          }
          emitEvent("media_ready", { chatMid, messageId: id, imagePath: path });
        } else {
          failOne(id);
        }
        return;
      }

      if (ct === "AUDIO") {
        let audioPath: string | null = null;
        for (const ext of ["m4a", "mp3", "aac", "ogg"]) {
          const p = mediaDest(id, ext);
          if (await isValidAudioFile(p)) {
            audioPath = p;
            break;
          }
          try {
            await Deno.remove(p);
          } catch { /* ignore */ }
        }
        if (!audioPath) {
          const got = await downloadAudioBytes(id, chatMid);
          if (got) {
            const ext = got.mime.includes("mpeg") || got.mime.includes("mp3")
              ? "mp3"
              : got.mime.includes("aac")
              ? "aac"
              : got.mime.includes("ogg")
              ? "ogg"
              : "m4a";
            const dest = mediaDest(id, ext);
            await Deno.writeFile(dest, got.buf);
            if (await isValidAudioFile(dest)) audioPath = dest;
            else {
              try {
                await Deno.remove(dest);
              } catch { /* ignore */ }
            }
          }
        }
        if (audioPath) {
          m.audioPath = audioPath;
          m.needsMedia = false;
          const cached = msgCache.get(chatMid);
          if (cached) {
            const row = cached.messages.find((x) => String(x.id) === id);
            if (row) {
              row.audioPath = audioPath;
              row.needsMedia = false;
            }
          }
          emitEvent("media_ready", {
            chatMid,
            messageId: id,
            imagePath: null,
            audioPath,
          });
        } else {
          failOne(id);
        }
        return;
      }

      if (ct === "FILE") {
        // No bubble preview; stop retry loops.
        m.needsMedia = false;
        const cached = msgCache.get(chatMid);
        if (cached) {
          const row = cached.messages.find((x) => String(x.id) === id);
          if (row) row.needsMedia = false;
        }
        return;
      }

      if (ct === "FLEX") {
        const flex = m.flex && typeof m.flex === "object"
          ? (m.flex as Json)
          : null;
        const urls = extractFlexImageUrls(flex?.contents);
        await mapPool(urls, 4, async (url) => {
          if (!client || !stdoutAlive || workGen !== gen || !epochOk()) return;
          const cached = await cacheFlexImage(url, mediaDir, {
            existingImage,
            writeImageFile,
            inFlight: flexImageInFlight,
          });
          if (cached && stdoutAlive && workGen === gen && epochOk()) {
            if (flex) {
              const images = flex.images && typeof flex.images === "object"
                ? (flex.images as Record<string, string>)
                : {};
              images[url] = cached;
              flex.images = images;
            }
            const cacheEntry = msgCache.get(chatMid);
            if (cacheEntry) {
              const row = cacheEntry.messages.find((x) => String(x.id) === id);
              if (row?.flex && typeof row.flex === "object") {
                const rowFlex = row.flex as Json;
                const rowImages =
                  rowFlex.images && typeof rowFlex.images === "object"
                    ? (rowFlex.images as Record<string, string>)
                    : {};
                rowImages[url] = cached;
                rowFlex.images = rowImages;
              }
            }
            emitEvent("flex_image_ready", { url, path: cached });
          }
        });
        m.needsMedia = false;
        const cacheEntry = msgCache.get(chatMid);
        if (cacheEntry) {
          const row = cacheEntry.messages.find((x) => String(x.id) === id);
          if (row) row.needsMedia = false;
        }
        return;
      }

      if (ct === "VIDEO") {
        const existingMp4 = await existingFile(mediaDest(id, "mp4"));
        if (existingMp4) {
          path = await existingImage(thumbDest(id)) ||
            await outgoingMedia.extractVideoThumb(existingMp4, id);
        }
      }
      if (!path && ct !== "VIDEO") {
        path = await existingFullImage(id);
      }

      if (!path && typeof m.imageUrl === "string" && m.imageUrl) {
        path = await cacheUrl(m.imageUrl, fullDest(id, "jpg"));
        if (path && (await isPreviewOrThumbImage(path))) {
          try {
            await Deno.copyFile(path, thumbDest(id));
            await Deno.remove(path);
          } catch { /* ignore */ }
          path = null;
        }
      }

      // OBS preview is UI-only — never write it over the full media slot.
      if (!path && client) {
        try {
          const file = await client.base.obs.downloadMessageData({
            messageId: id,
            isPreview: true,
            isSquare: false,
          });
          if (!epochOk()) return;
          const buf = new Uint8Array(await file.arrayBuffer());
          if (buf.length > 32 && isImageBytes(buf)) {
            await writeImageFile(thumbDest(id), buf);
          }
        } catch (e) {
          console.error("[hydrateMedia obs preview]", id, e);
        }
      }

      // Full original: TalkMessage.getData (E2EE-aware)
      if (!path) {
        const got = await refetchMessageData(chatMid, id, {
          allowNonImage: ct === "VIDEO",
        });
        if (got) {
          if (ct === "VIDEO") {
            path = await outgoingMedia.materializeVideoPreview(id, got.buf);
          } else if (isImageBytes(got.buf)) {
            path = await writeFullImage(id, got.buf, got.mime);
          }
        }
      }

      if (path && epochOk()) {
        // If hydrate somehow still got a preview, demote it to thumb and keep downloading.
        if (ct !== "VIDEO" && (await isPreviewOrThumbImage(path))) {
          try {
            await Deno.copyFile(path, thumbDest(id));
            if (!path.includes(".thumb.") && !path.includes(".full.")) {
              await Deno.remove(path);
            }
          } catch { /* ignore */ }
          const got = await refetchMessageData(chatMid, id, {
            allowNonImage: false,
          });
          if (got && isImageBytes(got.buf)) {
            path = await writeFullImage(id, got.buf, got.mime);
          } else {
            // Keep preview thumb rather than failing the bubble.
            path = await existingImage(thumbDest(id));
          }
        }
      }

      if (path && epochOk()) {
        const uiPath = await uiMediaPath(id, path);
        m.imagePath = uiPath || path;
        m.needsMedia = false;
        // Keep full-resolution path for viewer/download (ui path may be a thumb).
        if (ct === "VIDEO") {
          const vpath = await existingFile(mediaDest(id, "mp4"));
          if (vpath) m.filePath = vpath;
        } else {
          m.filePath = path.includes(".thumb.") ? null : path;
        }
        const cached = msgCache.get(chatMid);
        if (cached) {
          const row = cached.messages.find((x) => String(x.id) === id);
          if (row) {
            row.imagePath = m.imagePath;
            row.needsMedia = false;
            if (m.filePath) row.filePath = m.filePath;
          }
        }
        emitEvent("media_ready", {
          chatMid,
          messageId: id,
          imagePath: m.imagePath,
          filePath: m.filePath ?? (ct === "VIDEO" ? null : path),
        });
      } else if (epochOk()) {
        // Still show thumb in UI if we have one; mark failed only when nothing.
        const thumb = await existingImage(thumbDest(id));
        if (thumb) {
          m.imagePath = thumb;
          m.needsMedia = false;
          emitEvent("media_ready", {
            chatMid,
            messageId: id,
            imagePath: thumb,
            filePath: null,
          });
        } else {
          failOne(id);
        }
      }
    } catch (e) {
      console.error("[hydrateMedia worker]", e);
      if (normType(m.contentType) !== "FLEX") {
        try {
          failOne(String(m.id));
        } catch { /* ignore */ }
      }
    }
  };

  await mapPool(first, MEDIA_CONCURRENCY, (m) => work(m));
  if (!epochOk()) return;
  await mapPool(rest, MEDIA_CONCURRENCY, (m) => work(m));
}

async function hydratePreviews(chats: ChatRow[]) {
  if (!client || !stdoutAlive) return;
  const gen = workGen;
  const need = chats
    .filter((c) => {
      const L = previewLang();
      return c.lastActivity > 0 &&
        (!c.preview || c.preview === "Tap to open" || c.preview === L.tap ||
          isStaleChatEventPreview(c.preview));
    })
    .slice(0, PREVIEW_TOP);
  if (!need.length) return;

  let changed = false;
  const chatRowByMid = new Map<string, ChatRow>(
    (chatCache?.chats ?? []).map((r) => [r.mid, r]),
  );

  await mapPool(need, PREVIEW_CONCURRENCY, async (c) => {
    if (!client || !stdoutAlive || workGen !== gen) return;
    try {
      let cursor = boxCursor.get(c.mid);
      if (!cursor) {
        // refresh cursors cheaply only when missing
        await dedupe("boxes", async () => {
          const boxes = await client!.base.talk.getMessageBoxes({
            messageBoxListRequest: {},
          });
          if (!client || workGen !== gen) return;
          for (const box of boxes.messageBoxes ?? []) {
            const mid = String(box.id ?? "");
            storeBoxCursor(mid, box.lastDeliveredMessageId);
          }
        });
        cursor = boxCursor.get(c.mid);
      }
      if (!cursor) return;

      const messages = await client.base.talk.getPreviousMessagesV2WithRequest({
        request: {
          messageBoxId: c.mid,
          endMessageId: {
            messageId: cursor.messageId,
            deliveredTime: cursor.deliveredTime,
          },
          messagesCount: 1,
        },
      });
      if (!client || workGen !== gen || !stdoutAlive) return;
      const raw = messages?.[messages.length - 1] ?? messages?.[0];
      if (!raw) return;
      const summary = await summarizeRawMessage(raw, { withMedia: false });
      if (workGen !== gen || !stdoutAlive) return;
      const preview = previewLine(summary);
      c.preview = preview;
      const row = chatRowByMid.get(c.mid);
      if (row) row.preview = preview;
      changed = true;
      emitEvent("chat_preview", {
        mid: c.mid,
        preview,
        lastActivity: c.lastActivity,
      });
    } catch (e) {
      console.error("[hydratePreviews]", c.mid, e);
      if (!c.preview) {
        c.preview = previewLang().tap;
        emitEvent("chat_preview", {
          mid: c.mid,
          preview: c.preview,
          lastActivity: c.lastActivity,
        });
      }
    }
  });

  if (changed && chatCache) {
    try {
      await saveChatCache(chatCache);
    } catch (error) {
      console.error("[chat-preview-cache]", error);
    }
  }
}

async function buildFriendsList(): Promise<ChatRow[]> {
  const friends: ChatRow[] = [];
  for (const [mid, info] of contactIndex) {
    // Users / bots / OA use u… mids; skip groups (c…) and rooms (r…).
    if (!mid.startsWith("u")) continue;
    friends.push({
      mid,
      name: info.name || mid,
      kind: info.kind || "dm",
      picturePath: info.picturePath,
      avatarPath: await existingFile(join(avatarDir, `${mid}.jpg`)),
      lastActivity: 0,
      unread: 0,
      preview: "",
      muted: !!info.muted,
    });
  }
  friends.sort((a, b) =>
    a.name.localeCompare(b.name) || a.mid.localeCompare(b.mid)
  );
  return friends;
}

async function doListFriends(id: number | string | null, force = false) {
  if (!client) {
    fail(id, "not_logged_in");
    return;
  }
  await refreshCachePolicy();
  try {
    await loadDiskContacts();
    const cached = await buildFriendsList();
    const stale = force ||
      contactIndex.size === 0 ||
      Date.now() - contactsAt >= cachePolicy().contactsRefresh;

    // Stale-while-revalidate: show disk/memory cache immediately.
    if (cached.length > 0) {
      ok(id, { friends: cached, count: cached.length, cached: true });
      hydrateAvatars(cached);
      if (stale) {
        refreshContactIndex(force).then(async () => {
          const friends = await buildFriendsList();
          emitEvent("friends_updated", { friends, count: friends.length });
          hydrateAvatars(friends);
        }).catch((e) => console.error("[friends refresh]", e));
      }
      return;
    }

    await refreshContactIndex(true);
    const friends = await buildFriendsList();
    ok(id, { friends, count: friends.length, cached: false });
    hydrateAvatars(friends);
  } catch (e) {
    fail(id, e instanceof Error ? e.message : String(e));
  }
}

async function hydrateAvatars(chats: ChatRow[]) {
  const need = chats.filter((c) => c.picturePath && !c.avatarPath);
  if (!need.length) return;
  let changed = false;
  const chatRowByMid = new Map<string, ChatRow>(
    (chatCache?.chats ?? []).map((r) => [r.mid, r]),
  );
  await mapPool(need, AVATAR_CONCURRENCY, async (c) => {
    const path = await avatarPathFor(c.mid, c.picturePath);
    if (!path) return;
    c.avatarPath = path;
    const row = chatRowByMid.get(c.mid);
    if (row) row.avatarPath = path;
    changed = true;
    emitEvent("avatar_ready", { mid: c.mid, avatarPath: path });
  });
  if (changed && chatCache) {
    try {
      await saveChatCache(chatCache);
    } catch (error) {
      console.error("[chat-avatar-cache]", error);
    }
  }
}

function touchChatPreviewFromMessage(message: Json) {
  void upsertChatFromMessage(message);
}

async function resolveContactInfo(mid: string): Promise<ContactInfo> {
  return await resolveIdentity(mid, {
    contactIndex,
    getTalk: () => client?.base.talk ?? null,
    saveContacts: saveDiskContacts,
  });
}

const contactSyncRuntime = {
  contactIndex,
  senderPictureCache,
  clearSenderName: (mid: string) => {
    senderNameCache.delete(mid);
  },
  getTalk: () => client?.base.talk ?? null,
  saveContacts: saveDiskContacts,
  getChatCache: () => chatCache,
  saveChatCache,
  existingAvatar: (mid: string) => existingFile(join(avatarDir, `${mid}.jpg`)),
  hydrateAvatars,
  emitEvent,
};

async function upsertChatFromMessage(message: Json) {
  const peer = messageChatMid(message);
  if (!peer) return;
  const preview = previewLine(message);
  const activity = Number(message.createdTime ?? 0);
  if (!chatCache) {
    chatCache = { version: CHAT_CACHE_VERSION, at: Date.now(), chats: [] };
  }

  let row = chatCache.chats.find((x) => x.mid === peer);
  let created = false;
  if (!row) {
    const info = await resolveContactInfo(peer);
    row = {
      mid: peer,
      name: info.name,
      kind: info.kind,
      picturePath: info.picturePath,
      avatarPath: await existingFile(join(avatarDir, `${peer}.jpg`)),
      lastActivity: activity,
      unread: 0,
      preview,
      muted: info.muted,
    };
    created = true;
  } else {
    row.preview = preview;
    if (activity > row.lastActivity) row.lastActivity = activity;
    if (!row.name || row.name === peer) {
      const info = await resolveContactInfo(peer);
      row.name = info.name;
      row.kind = info.kind || row.kind;
      row.picturePath = info.picturePath ?? row.picturePath ?? null;
    }
  }

  chatCache.chats = [row, ...chatCache.chats.filter((c) => c.mid !== peer)];
  chatCache.at = Date.now();
  try {
    await saveChatCache(chatCache);
  } catch (error) {
    console.error("[chat-message-cache]", peer, error);
  }

  emitEvent("chat_upsert", { chat: row, created });
  emitEvent("chat_preview", { mid: peer, preview, lastActivity: activity });
  if (row.picturePath && !row.avatarPath) {
    hydrateAvatars([row]);
  }
}

/**
 * Hydrate media for a just-received TalkMessage using tm.getData() directly.
 * refetchMessageData() walks recent history and often misses the brand-new id.
 */
async function hydrateLiveMedia(
  tm: TalkMessage,
  message: Json,
  chatMid: string,
) {
  if (!client || !stdoutAlive) return;
  const id = String(message.id ?? "");
  const ct = normType(message.contentType);
  if (!id) return;

  if (ct === "STICKER" || ct === "AUDIO" || ct === "FILE" || ct === "FLEX") {
    await hydrateMedia([message], chatMid, { isolated: true });
    return;
  }

  const fail = () => {
    if (!stdoutAlive) return;
    emitEvent("media_failed", { chatMid, messageId: id });
  };

  try {
    let path = await existingFullImage(id);

    if (!path) {
      try {
        const blob = await tm.getData(false);
        const buf = new Uint8Array(await blob.arrayBuffer());
        if (ct === "VIDEO") {
          path = await outgoingMedia.materializeVideoPreview(id, buf);
        } else if (isImageBytes(buf)) {
          path = await writeFullImage(id, buf, blob.type || "");
        } else if (buf.length > 1024) {
          // Some video payloads lack an image magic header.
          path = await outgoingMedia.materializeVideoPreview(id, buf);
        }
      } catch (e) {
        console.error("[hydrateLive getData]", id, e);
      }
    }

    if (!path && typeof message.imageUrl === "string" && message.imageUrl) {
      path = await cacheUrl(String(message.imageUrl), fullDest(id, "jpg"));
      if (path && (await isPreviewOrThumbImage(path))) {
        try {
          await Deno.copyFile(path, thumbDest(id));
          await Deno.remove(path);
        } catch { /* ignore */ }
        path = null;
      }
    }

    if (!path && client) {
      try {
        const file = await client.base.obs.downloadMessageData({
          messageId: id,
          isPreview: true,
          isSquare: false,
        });
        const buf = new Uint8Array(await file.arrayBuffer());
        if (buf.length > 32 && isImageBytes(buf)) {
          await writeImageFile(thumbDest(id), buf);
        }
      } catch (e) {
        console.error("[hydrateLive obs preview]", id, e);
      }
    }

    if (!path) {
      const got = await refetchMessageData(chatMid, id, {
        allowNonImage: ct === "VIDEO",
      });
      if (got) {
        if (ct === "VIDEO") {
          path = await outgoingMedia.materializeVideoPreview(id, got.buf);
        } else if (isImageBytes(got.buf)) {
          path = await writeFullImage(id, got.buf, got.mime);
        }
      }
    }

    if (!path) {
      path = await existingImage(thumbDest(id));
    }

    if (!path) {
      fail();
      return;
    }

    const uiPath = await uiMediaPath(id, path);
    const imagePath = uiPath || path;
    let filePath: string | null = null;
    if (ct === "VIDEO") {
      filePath = await existingFile(mediaDest(id, "mp4"));
    } else if (!path.includes(".thumb.")) {
      filePath = path;
    }

    message.imagePath = imagePath;
    message.needsMedia = false;
    if (filePath) message.filePath = filePath;

    const cached = msgCache.get(chatMid);
    if (cached) {
      const row = cached.messages.find((x) => String(x.id) === id);
      if (row) {
        row.imagePath = imagePath;
        row.needsMedia = false;
        if (filePath) row.filePath = filePath;
      }
    }

    emitEvent("media_ready", {
      chatMid,
      messageId: id,
      imagePath,
      filePath,
    });
  } catch (e) {
    console.error("[hydrateLiveMedia]", id, e);
    fail();
  }
}

function sentMessagePayload(
  sent:
    | { id?: unknown; createdTime?: unknown; contentType?: unknown }
    | null
    | undefined,
  chatMid: string,
  text: string,
): Json {
  return {
    id: String(sent?.id ?? ""),
    text,
    from: myMid(),
    to: chatMid,
    mine: true,
    createdTime: Number(sent?.createdTime ?? Date.now()),
    contentType: normType(sent?.contentType ?? "NONE"),
    imagePath: null,
    imageUrl: null,
    audioPath: null,
    stickerId: null,
    stickerPackageId: null,
    flex: null,
    durationMs: null,
    needsMedia: false,
  };
}

async function handle(req: Json) {
  const id = (req.id as number | string | null) ?? null;
  const method = String(req.method ?? "");
  const params = (req.params ?? {}) as Json;

  try {
    switch (method) {
      case "resolve_sender_avatar": {
        const avatarPath = await resolveSenderAvatar(params.senderMid, {
          existingPath: (mid) => existingFile(join(avatarDir, `${mid}.jpg`)),
          resolveContact: (mid) =>
            resolveSenderPicture(mid, {
              contactIndex,
              senderPictureCache,
              getTalk: () => client?.base.talk ?? null,
            }),
          avatarPathFor,
          dedupe,
          emitReady: (mid, avatarPath) =>
            emitEvent("avatar_ready", { mid, avatarPath }),
        });
        ok(id, { avatarPath });
        break;
      }
      case "ping":
        ok(id, { pong: true, version: "0.2.0" });
        break;
      case "login_qr":
        await commands.loginQr(id);
        break;
      case "login_password":
        passwordLoginActive = true;
        try {
          await commands.loginPassword(id, params);
        } finally {
          passwordLoginActive = false;
        }
        break;
      case "login_token":
        await commands.loginToken(id, params.token as string | undefined);
        break;
      case "list_chats":
        await commands.listChats(id, !!params.force);
        break;
      case "fetch_older_messages":
        await commands.fetchOlderMessages(
          id,
          String(params.chatMid ?? ""),
          params.before,
        );
        break;
      case "fetch_messages":
        await commands.fetchMessages(
          id,
          String(params.chatMid ?? ""),
          Number(params.limit ?? 50),
          !!params.force,
          !!params.background,
        );
        break;
      case "list_album_photos": {
        if (!client) throw new Error("not_logged_in");
        const album = extractAlbum({
          serviceType: "AB",
          cafeId: params.albumId,
          chatId: params.chatMid,
        });
        if (!album) throw new Error("Invalid album reference");
        ok(
          id,
          await albumService(client.base).photos(
            album,
            typeof params.cursor === "string" ? params.cursor : "",
          ),
        );
        break;
      }
      case "download_album_photo": {
        if (!client) throw new Error("not_logged_in");
        const album = extractAlbum({
          serviceType: "AB",
          cafeId: params.albumId,
          chatId: params.chatMid,
        });
        if (
          !album || typeof params.oid !== "string" ||
          !/^[a-zA-Z0-9._-]+$/.test(params.oid) ||
          (params.kind !== "image" && params.kind !== "video")
        ) throw new Error("Invalid album photo");
        const path = join(
          mediaDir,
          `album-${album.albumId}-${params.oid}.${
            params.kind === "video" ? "mp4" : "jpg"
          }`,
        );
        try {
          if ((await Deno.stat(path)).size > 0) {
            ok(id, { path });
            break;
          }
        } catch { /* Download cache miss. */ }
        const bytes = await albumService(client.base).download(album, {
          oid: params.oid,
          kind: params.kind,
        });
        if (!bytes.length) throw new Error("Album photo is empty");
        const temporary = `${path}.${crypto.randomUUID()}.tmp`;
        try {
          await Deno.writeFile(temporary, bytes, { mode: 0o600 });
          await Deno.rename(temporary, path);
        } finally {
          try {
            await Deno.remove(temporary);
          } catch { /* Already renamed. */ }
        }
        ok(id, { path });
        break;
      }
      case "list_notes":
      case "get_note":
      case "create_note":
      case "update_note":
      case "delete_note":
      case "list_note_comments":
      case "create_note_comment": {
        await handleNoteCommand(id, method, params, {
          getClient: () => client,
          contactIndex,
          ok,
          fail,
        });
        break;
      }
      case "send_location":
        await commands.sendLocation(
          id,
          String(params.chatMid ?? ""),
          params.location,
        );
        break;
      case "react_message": {
        if (!client) throw new Error("not_logged_in");
        await reactMessage(
          client,
          String(params.messageId ?? ""),
          params.reaction,
        );
        ok(id, {});
        break;
      }
      case "send_message":
        await commands.sendMessage(
          id,
          String(params.chatMid ?? ""),
          String(params.text ?? ""),
          params.reply,
        );
        break;
      case "send_audio":
        await outgoingMedia.sendAudio(
          id,
          String(params.chatMid ?? ""),
          String(params.filePath ?? ""),
          params.durationMs != null ? Number(params.durationMs) : undefined,
        );
        break;
      case "send_media":
        await outgoingMedia.sendMedia(
          id,
          String(params.chatMid ?? ""),
          String(params.filePath ?? ""),
          typeof params.oType === "string" ? params.oType : "auto",
          params.durationMs != null ? Number(params.durationMs) : undefined,
          typeof params.fileName === "string" ? params.fileName : undefined,
        );
        break;
      case "download_media":
        await outgoingMedia.downloadMedia(
          id,
          String(params.chatMid ?? ""),
          String(params.messageId ?? ""),
        );
        break;
      case "send_sticker":
        await stickers.send(
          id,
          String(params.chatMid ?? ""),
          String(params.stickerId ?? ""),
          String(params.packageId ?? params.stickerPackageId ?? ""),
          typeof params.version === "string" ? params.version : undefined,
        );
        break;
      case "list_stickers":
        await stickers.list(id);
        break;
      case "mark_read":
        await commands.markRead(
          id,
          String(params.chatMid ?? ""),
          String(params.lastMessageId ?? ""),
        );
        break;
      case "call_start":
        calls.setCallAudioDevices(
          typeof params.audioInput === "string" ? params.audioInput : undefined,
          typeof params.audioOutput === "string"
            ? params.audioOutput
            : undefined,
        );
        calls.setCallVideoDevice(
          typeof params.videoInput === "string" ? params.videoInput : undefined,
          params.mirror,
        );
        calls.setCallGains(params.micGain, params.spkGain);
        await calls.doCallStart(
          id,
          String(params.mid ?? params.chatMid ?? ""),
          params.callType === "VIDEO" ? "VIDEO" : "AUDIO",
        );
        break;
      case "call_answer":
        calls.setCallAudioDevices(
          typeof params.audioInput === "string" ? params.audioInput : undefined,
          typeof params.audioOutput === "string"
            ? params.audioOutput
            : undefined,
        );
        calls.setCallVideoDevice(
          typeof params.videoInput === "string" ? params.videoInput : undefined,
          params.mirror,
        );
        calls.setCallGains(params.micGain, params.spkGain);
        await calls.doCallAnswer(id);
        break;
      case "call_decline":
        await calls.doCallDecline(id);
        break;
      case "call_end":
        await calls.doCallEnd(id);
        break;
      case "call_set_audio": {
        ok(id, calls.updateCallAudio(params));
        break;
      }
      case "call_set_video": {
        ok(id, calls.updateCallVideo(params));
        break;
      }
      case "send_postback": {
        if (!client) {
          fail(id, "not_logged_in");
          break;
        }
        const chatMid = String(params.chatMid ?? "");
        const messageId = String(params.messageId ?? "");
        const data = String(params.data ?? "");
        const uri = params.uri != null ? String(params.uri) : "";
        try {
          await client.base.talk.sendPostback({
            request: {
              messageId,
              url: uri || `line://postback?data=${encodeURIComponent(data)}`,
              chatMID: chatMid,
              originMID: myMid(),
            },
          });
          ok(id, { sent: true });
        } catch (e) {
          // Fallback: send the data/label as a normal chat message.
          try {
            const text = data || uri || "OK";
            try {
              const chat = await client!.getChat(chatMid);
              await chat.sendMessage(text);
            } catch {
              await client!.base.talk.sendMessage({
                to: chatMid,
                text,
                e2ee: true,
              });
            }
            msgCache.delete(chatMid);
            ok(id, { sent: true, fallback: "message" });
          } catch {
            fail(id, e instanceof Error ? e.message : String(e));
          }
        }
        break;
      }
      case "clear_cache": {
        const kind = String(params.kind ?? "all");
        if (kind === "messages" || kind === "all") {
          await commands.clearHistory();
        }
        const wipe = async (dir: string) => {
          try {
            for await (const e of Deno.readDir(dir)) {
              if (e.isFile) {
                try {
                  await Deno.remove(join(dir, e.name));
                } catch { /* ignore */ }
              }
            }
          } catch { /* ignore */ }
        };
        if (kind === "media" || kind === "all") await wipe(mediaDir);
        if (kind === "stickers" || kind === "all") await wipe(stickerDir);
        if (kind === "avatars" || kind === "all") await wipe(avatarDir);
        if (kind === "messages" || kind === "all") await wipe(msgDiskDir);
        if (kind === "chats" || kind === "all") {
          try {
            await Deno.remove(chatCachePath);
          } catch { /* ignore */ }
          try {
            await Deno.remove(contactCachePath);
          } catch { /* ignore */ }
          chatCache = null;
          contactIndex.clear();
          senderPictureCache.clear();
          senderNameCache.clear();
          contactsAt = 0;
        }
        if (kind === "messages" || kind === "all") {
          msgCache.clear();
        }
        ok(id, { cleared: kind });
        break;
      }
      case "list_friends": {
        await doListFriends(id, !!params.force);
        break;
      }
      case "add_friend": {
        if (!client) {
          fail(id, "not_logged_in");
          break;
        }
        const userid = String(params.userid ?? "").replace(/^@/, "");
        try {
          const findByUserId = client.base.talk
            .findContactByUserid as unknown as (
              args: { userid: string },
            ) => Promise<{
              mid?: string;
              displayName?: string;
              displayNameOverridden?: string;
              picturePath?: string;
            }>;
          const contact = await findByUserId({ userid });
          const mid = contact?.mid;
          if (!mid) {
            fail(id, "user_not_found");
            break;
          }
          try {
            const requestFriend = client.base.talk
              .tryFriendRequest as unknown as (
                args: {
                  mid: string;
                  method: string;
                  friendRequestParams: string;
                },
              ) => Promise<unknown>;
            await requestFriend({
              mid,
              method: "USERID",
              friendRequestParams: userid,
            });
          } catch {
            /* already friends / different API shape */
          }
          const displayName = contactDisplayName(contact, userid);
          contactIndex.set(String(mid), {
            name: displayName,
            picturePath: contact.picturePath ?? null,
            kind: "dm",
            muted: false,
          });
          await saveDiskContacts();
          ok(id, {
            mid,
            displayName,
          });
        } catch (e) {
          fail(id, e instanceof Error ? e.message : String(e));
        }
        break;
      }
      case "mute_chat": {
        if (!client) {
          fail(id, "not_logged_in");
          break;
        }
        const mid = String(params.mid ?? params.chatMid ?? "");
        const muted = !!params.muted;
        if (!mid.startsWith("u")) {
          fail(id, "mute_dm_only");
          break;
        }
        try {
          await client.base.talk.updateContactSetting({
            reqSeq: await client.base.getReqseq(),
            mid,
            flag: "CONTACT_SETTING_NOTIFICATION_DISABLE",
            value: muted ? "true" : "false",
          });
          const cur = contactIndex.get(mid);
          if (cur) cur.muted = muted;
          else {
            contactIndex.set(mid, {
              name: mid,
              picturePath: null,
              kind: "dm",
              muted,
            });
          }
          await saveDiskContacts();
          if (chatCache) {
            const row = chatCache.chats.find((c) => c.mid === mid);
            if (row) row.muted = muted;
          }
          emitEvent("chat_mute", { mid, muted });
          ok(id, { mid, muted });
        } catch (e) {
          fail(id, e instanceof Error ? e.message : String(e));
        }
        break;
      }
      case "rename_friend": {
        if (!client) {
          fail(id, "not_logged_in");
          break;
        }
        const mid = String(params.mid ?? "").trim();
        const name = String(params.name ?? "");
        try {
          const renamed = await renameContact(mid, name, {
            ...contactSyncRuntime,
            getReqseq: () => client!.base.getReqseq(),
            updateContactSetting: (args) =>
              client!.base.talk.updateContactSetting(args),
          });
          const friends = await buildFriendsList();
          emitEvent("friends_updated", { friends, count: friends.length });
          ok(id, renamed);
        } catch (e) {
          fail(id, e instanceof Error ? e.message : String(e));
        }
        break;
      }
      case "logout":
        cancelBootRestore();
        cancelBackgroundWork();
        activateClient(null);
        await calls.shutdownCalls();
        stickers.resetOwnedCache();
        try {
          await clearAuth();
        } catch { /* ignore */ }
        listening = false;
        chatCache = null;
        senderPictureCache.clear();
        senderNameCache.clear();
        msgCache.clear();
        contactIndex.clear();
        boxCursor.clear();
        mediaEpoch.clear();
        rawMessageBatchCache.clear();
        await commands.clearHistory();
        ok(id, {});
        break;
      default:
        fail(id, `unknown_method:${method}`);
    }
  } catch (e) {
    fail(id, e instanceof Error ? e.message : String(e));
  }
}

const [, bootAuth, bootDevice] = await Promise.all([
  loadDiskContacts(),
  loadAuth(),
  loadAuthDevice(),
]);
void stickers.loadIndex();
const needsAndroidRelogin = !!bootAuth && bootDevice === "DESKTOPWIN";

emitEvent("ready", {
  dataDir,
  sidecar: fromFileUrl(import.meta.url),
  hasAuth: !!bootAuth && !needsAndroidRelogin,
  device: needsAndroidRelogin ? "" : bootDevice,
});

async function pruneExpiredDiskCache() {
  try {
    const pol = await refreshCachePolicy();
    if (pol.diskMsg >= FOREVER_MS && pol.diskChat >= FOREVER_MS) return;
    const now = Date.now();
    const pruneDir = async (
      dir: string,
      maxAgeMs: number,
      filter?: (name: string) => boolean,
    ) => {
      if (maxAgeMs <= 0 || maxAgeMs >= FOREVER_MS) return;
      const toRemove: string[] = [];
      try {
        for await (const entry of Deno.readDir(dir)) {
          if (!entry.isFile) continue;
          if (filter && !filter(entry.name)) continue;
          const p = join(dir, entry.name);
          try {
            const st = await Deno.stat(p);
            const mtime = Number(st.mtime?.getTime?.() ?? 0);
            if (mtime > 0 && now - mtime > maxAgeMs) {
              toRemove.push(p);
            }
          } catch { /* ignore */ }
        }
      } catch { /* ignore */ }
      await mapPool(toRemove, 8, async (p) => {
        try {
          await Deno.remove(p);
        } catch { /* ignore */ }
      });
    };
    await Promise.all([
      pruneDir(msgDiskDir, pol.diskMsg),
      pruneDir(mediaDir, pol.diskMsg),
      pruneDir(avatarDir, pol.diskChat),
      pol.animMiss > 0
        ? pruneDir(stickerDir, pol.animMiss, (n) => n.endsWith(".anim.miss"))
        : Promise.resolve(),
    ]);
  } catch (e) {
    console.error("[cache-prune]", e);
  }
}
const pruneTimer = setTimeout(() => {
  void pruneExpiredDiskCache();
}, 30_000);
Deno.unrefTimer?.(pruneTimer);

async function runBootRestore(
  bootAuth: string,
  device: "ANDROID" | "ANDROIDSECONDARY",
) {
  cancelBootRestore();
  const controller = new AbortController();
  bootRestoreController = controller;
  const result = await restoreSessionWithRetry({
    signal: controller.signal,
    attempt: async () => {
      const storage = new CachedFileStorage(storagePath);
      const next = await loginWithAuthToken(bootAuth, {
        device,
        version: LINE_VERSION,
        legy: lineLegy,
        storage,
      });
      const profile = next.base.profile ?? await next.getMyProfile();
      return { client: next, profile };
    },
    onRetry: ({ attempt, retryInMs, error }) => {
      console.warn(
        `[boot restore] transient failure (attempt ${attempt}, retry in ${retryInMs}ms):`,
        error,
      );
      emitEvent("session_reconnecting", { attempt, retryInMs, error });
    },
  });
  if (bootRestoreController === controller) {
    bootRestoreController = null;
  }
  switch (result.kind) {
    case "aborted":
      return;
    case "restored": {
      if (controller.signal.aborted) return;
      authDead = false;
      activateClient(result.value.client, device);
      if (result.value.client.authToken !== bootAuth) {
        await saveAuth(result.value.client.authToken, device);
      }
      if (controller.signal.aborted || client !== result.value.client) return;
      patchE2eeGuards();
      listener.start();
      emitEvent("session", await myProfilePayload(result.value.profile));
      return;
    }
    case "revoked":
      authDead = true;
      console.error("[boot restore] session revoked:", result.error);
      await clearAuth();
      emitEvent("session_failed", {
        error: result.error,
        reason: "revoked",
      });
      return;
    case "recoverable_failed":
      console.error(
        "[boot restore] failed (keeping saved auth):",
        result.error,
      );
      emitEvent("session_failed", {
        error: result.error,
        reason: "recoverable",
      });
      return;
    default: {
      const _exhaustive: never = result;
      return _exhaustive;
    }
  }
}

// Legacy DESKTOPWIN tokens cannot do reliable PLANET calls (docs require ANDROID*).
if (needsAndroidRelogin) {
  console.error(
    "[auth] DESKTOPWIN session detected — clearing auth. Re-scan QR for ANDROIDSECONDARY (required for voice calls per linejs docs).",
  );
  await clearAuth();
  emitEvent("session_failed", {
    error: "relogin_android_required",
    reason: "revoked",
  });
} else if (bootAuth) {
  const device = bootDevice === "ANDROID" || bootDevice === "ANDROIDSECONDARY"
    ? bootDevice
    : "ANDROIDSECONDARY";
  void runBootRestore(bootAuth, device);
}

const decoder = new TextDecoder();
let buf = "";
for await (const chunk of Deno.stdin.readable) {
  buf += decoder.decode(chunk, { stream: true });
  while (true) {
    const nl = buf.indexOf("\n");
    if (nl < 0) break;
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    try {
      handle(JSON.parse(line) as Json);
    } catch (e) {
      fail(null, `bad_json:${e}`);
    }
  }
}
