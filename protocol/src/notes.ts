import type { Client } from "@evex/linejs";
import type { ContactInfo } from "./chat_identity.ts";

const NOTE_CHANNEL_ID = "1341209850";
const GROUP_MID_RE = /^c[a-f0-9]{32}$/;
const USER_MID_RE = /^u[a-f0-9]{32}$/;
const OTO_GROUP_ID_RE = /^o[a-f0-9]{32}$/;
const NOTE_ID_RE = /^\d{1,32}$/;
const NOTE_CURSOR_RE = /^(\d{1,32}):(\d{1,20})$/;

const KNOWN_CONTENTS_KEYS = new Set([
  "text",
  "contentsStyle",
  "media",
  "stickers",
  "locations",
  "textMeta",
  "sticonMetas",
  "sharedPostId",
]);

export type NoteEditDisabledReason =
  | "not_owner"
  | "rich_content"
  | "not_editable";

export type NoteAttachments = {
  photoCount: number;
  videoCount: number;
  stickerCount: number;
  locationCount: number;
  hasLinkPreview: boolean;
  linkTitle: string | null;
  linkUrl: string | null;
  hasOtherRichContent: boolean;
};

export type NoteItem = {
  id: string;
  chatMid: string;
  homeId: string;
  authorMid: string | null;
  authorName: string;
  isMine: boolean;
  text: string;
  createdTime: number;
  updatedTime: number;
  likeCount: number;
  commentCount: number;
  liked: boolean;
  allowComment: boolean;
  attachments: NoteAttachments;
  editable: boolean;
  editDisabledReason: NoteEditDisabledReason | null;
};

export type NotePage = {
  notes: NoteItem[];
  nextCursor: string | null;
  totalCount: number | null;
};

export type NoteCommentAttachments = {
  photoCount: number;
  stickerCount: number;
  otherCount: number;
};

export type NoteComment = {
  id: string;
  noteId: string;
  authorMid: string | null;
  authorName: string;
  isMine: boolean;
  text: string;
  createdTime: number;
  attachments: NoteCommentAttachments;
};

export type CommentPage = {
  comments: NoteComment[];
  nextCursor: string | null;
  totalCount: number | null;
};

export type DeleteNoteResult = {
  deleted: true;
  chatMid: string;
  noteId: string;
};

export type CreateNoteCommentResult = {
  comment: NoteComment | null;
  chatMid: string;
  noteId: string;
};

export type NoteCommandMethod =
  | "list_notes"
  | "get_note"
  | "create_note"
  | "update_note"
  | "delete_note"
  | "list_note_comments"
  | "create_note_comment";

export type NoteBase =
  & Pick<
    Client["base"],
    "fetch" | "endpoint" | "request" | "channel" | "config"
  >
  & {
    authToken?: string;
    profile?: { mid: string };
  };

export type NoteCommandContext = {
  getClient: () => { base: NoteBase } | null;
  contactIndex: ReadonlyMap<string, Pick<ContactInfo, "kind">>;
  ok: (id: number | string | null, result?: unknown) => void;
  fail: (id: number | string | null, error: string) => void;
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function field(value: unknown, key: string): unknown {
  return isRecord(value) && key in value ? value[key] : undefined;
}

function nonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    if (value.charCodeAt(i) < 32 || value.charCodeAt(i) === 127) return true;
  }
  return false;
}

function nonNegInt(value: unknown, fallback = 0): number {
  if (typeof value === "number" && Number.isFinite(value) && value >= 0) {
    return Math.trunc(value);
  }
  if (typeof value === "string" && /^\d+$/.test(value)) {
    const parsed = Number(value);
    if (Number.isSafeInteger(parsed) && parsed >= 0) return parsed;
  }
  return fallback;
}

function optionalNonNegInt(value: unknown): number | null {
  if (value === undefined || value === null) return null;
  if (typeof value === "number" && Number.isFinite(value) && value >= 0) {
    return Math.trunc(value);
  }
  if (typeof value === "string" && /^\d+$/.test(value)) {
    const parsed = Number(value);
    if (Number.isSafeInteger(parsed) && parsed >= 0) return parsed;
  }
  return null;
}

function validHttpUrl(value: unknown): string | null {
  const raw = nonEmptyString(value);
  if (!raw) return null;
  try {
    const url = new URL(raw);
    if (url.protocol === "http:" || url.protocol === "https:") {
      return url.href;
    }
  } catch { /* ignore invalid link URLs */ }
  return null;
}

export function validateChatMid(
  chatMid: unknown,
  chatKind?: string,
): { kind: "group" | "dm"; chatMid: string } {
  if (typeof chatMid !== "string") {
    throw new Error("notes_unsupported_chat");
  }
  const trimmed = chatMid.trim();
  if (chatKind === "bot") {
    throw new Error("notes_unsupported_chat");
  }
  if (GROUP_MID_RE.test(trimmed)) {
    return { kind: "group", chatMid: trimmed };
  }
  if (USER_MID_RE.test(trimmed)) {
    return { kind: "dm", chatMid: trimmed };
  }
  throw new Error("notes_unsupported_chat");
}

export function validateNoteId(noteId: unknown): string {
  if (
    typeof noteId === "number" && Number.isSafeInteger(noteId) && noteId > 0
  ) {
    return String(noteId);
  }
  if (typeof noteId === "string" && NOTE_ID_RE.test(noteId.trim())) {
    return noteId.trim();
  }
  throw new Error("invalid_note_id");
}

export function validateNoteText(text: unknown): string {
  if (typeof text !== "string" || text.trim().length === 0) {
    throw new Error("note_text_empty");
  }
  return text;
}

export function parseNoteCursor(
  cursor: unknown,
): { postId: string; updatedTime: string } | null {
  if (cursor === undefined || cursor === null || cursor === "") {
    return null;
  }
  if (typeof cursor !== "string") {
    throw new Error("invalid_note_cursor");
  }
  const match = NOTE_CURSOR_RE.exec(cursor);
  if (!match) {
    throw new Error("invalid_note_cursor");
  }
  return { postId: match[1], updatedTime: match[2] };
}

export function parseCommentCursor(cursor: unknown): string | null {
  if (cursor === undefined || cursor === null || cursor === "") {
    return null;
  }
  if (
    typeof cursor !== "string" || cursor.trim().length === 0 ||
    hasControlChars(cursor)
  ) {
    throw new Error("invalid_comment_cursor");
  }
  return cursor;
}

function assertEnvelopeOk(value: unknown): { result: unknown } {
  if (!isRecord(value)) {
    throw new Error("Invalid note service response");
  }
  const code = field(value, "code");
  if (code !== 0) {
    const message = typeof field(value, "message") === "string"
      ? String(field(value, "message")).trim()
      : "";
    const err = new Error(
      `Note service error ${String(code ?? "unknown")}${
        message ? `: ${message}` : ""
      }`,
    );
    (err as Error & { lineCode?: unknown }).lineCode = code;
    throw err;
  }
  return { result: field(value, "result") };
}

function parseAuthor(
  userInfo: unknown,
  myMid: string,
): { authorMid: string | null; authorName: string; isMine: boolean } {
  const rawMid = nonEmptyString(field(userInfo, "mid"));
  const rawWriter = nonEmptyString(field(userInfo, "writerMid"));
  const authorMid = rawMid && USER_MID_RE.test(rawMid) ? rawMid : null;
  const writerMatches = rawWriter === null || rawWriter === authorMid;
  const authorName = typeof field(userInfo, "nickname") === "string"
    ? String(field(userInfo, "nickname")).trim()
    : "";
  const isMine = Boolean(
    myMid && authorMid !== null && authorMid === myMid && writerMatches,
  );
  return { authorMid, authorName, isMine };
}

function hasBlockingRichContent(attachments: NoteAttachments): boolean {
  return (
    attachments.photoCount > 0 ||
    attachments.videoCount > 0 ||
    attachments.stickerCount > 0 ||
    attachments.locationCount > 0 ||
    attachments.hasOtherRichContent
  );
}

function parseNoteAttachments(
  contents: unknown,
  additionalContents: unknown,
  text: string,
): NoteAttachments {
  let photoCount = 0;
  let videoCount = 0;
  let stickerCount = 0;
  let locationCount = 0;
  let hasOtherRichContent = false;

  const media = field(contents, "media");
  if (Array.isArray(media)) {
    for (const item of media) {
      const kind = String(field(item, "type") ?? "").toUpperCase();
      if (kind === "PHOTO" || kind === "IMAGE") {
        photoCount += 1;
      } else if (kind === "VIDEO") {
        videoCount += 1;
      } else {
        hasOtherRichContent = true;
      }
    }
  } else if (media !== undefined && media !== null) {
    hasOtherRichContent = true;
  }

  const stickers = field(contents, "stickers");
  if (Array.isArray(stickers)) {
    stickerCount = stickers.length;
  } else if (stickers !== undefined && stickers !== null) {
    hasOtherRichContent = true;
  }

  const locations = field(contents, "locations");
  if (Array.isArray(locations)) {
    locationCount = locations.length;
  } else if (locations !== undefined && locations !== null) {
    hasOtherRichContent = true;
  }

  const textMeta = field(contents, "textMeta");
  if (Array.isArray(textMeta) ? textMeta.length > 0 : textMeta != null) {
    hasOtherRichContent = true;
  }

  const sticonMetas = field(contents, "sticonMetas");
  if (
    Array.isArray(sticonMetas) ? sticonMetas.length > 0 : sticonMetas != null
  ) {
    hasOtherRichContent = true;
  }

  const sharedPostId = field(contents, "sharedPostId");
  if (
    sharedPostId !== undefined && sharedPostId !== null && sharedPostId !== ""
  ) {
    hasOtherRichContent = true;
  }

  if (isRecord(contents)) {
    for (const [key, val] of Object.entries(contents)) {
      if (KNOWN_CONTENTS_KEYS.has(key)) continue;
      if (val === undefined || val === null) continue;
      if (Array.isArray(val) && val.length === 0) continue;
      if (typeof val === "string" && val.length === 0) continue;
      hasOtherRichContent = true;
    }
  }

  let hasLinkPreview = false;
  let linkTitle: string | null = null;
  let linkUrl: string | null = null;
  if (isRecord(additionalContents)) {
    linkTitle = nonEmptyString(field(additionalContents, "title")) ??
      nonEmptyString(field(additionalContents, "main"));
    const urlObj = field(additionalContents, "url");
    linkUrl = validHttpUrl(field(urlObj, "targetUrl")) ??
      validHttpUrl(field(additionalContents, "url"));
    hasLinkPreview = Boolean(linkTitle || linkUrl);
    if (
      text.trim().length === 0 && Object.keys(additionalContents).length > 0
    ) {
      hasOtherRichContent = true;
    }
  }

  return {
    photoCount,
    videoCount,
    stickerCount,
    locationCount,
    hasLinkPreview,
    linkTitle,
    linkUrl,
    hasOtherRichContent,
  };
}

export function parseNotePost(
  rawPost: unknown,
  ctx: { chatMid: string; homeId: string; myMid: string },
): NoteItem {
  if (!isRecord(rawPost)) {
    throw new Error("Invalid note post payload");
  }
  const postInfo = field(rawPost, "postInfo");
  if (!isRecord(postInfo)) {
    throw new Error("Missing postInfo in note payload");
  }
  const id = validateNoteId(field(postInfo, "postId"));
  const resolvedHomeId = nonEmptyString(field(postInfo, "homeId")) ??
    ctx.homeId;
  const userInfo = field(rawPost, "userInfo");
  const { authorMid, authorName, isMine } = parseAuthor(userInfo, ctx.myMid);

  const contents = field(rawPost, "contents");
  const rawText = field(contents, "text");
  const text = typeof rawText === "string" ? rawText : "";
  const additionalContents = field(rawPost, "additionalContents");
  const attachments = parseNoteAttachments(contents, additionalContents, text);

  const createdTime = nonNegInt(field(postInfo, "createdTime"), 0);
  const updatedTime = nonNegInt(field(postInfo, "updatedTime"), createdTime);
  const likeCount = nonNegInt(field(postInfo, "likeCount"), 0);
  const commentCount = nonNegInt(field(postInfo, "commentCount"), 0);
  const liked = field(postInfo, "liked") === true;
  const allowComment = field(postInfo, "allowComment") !== false;
  const serverAllowEdit = field(postInfo, "allowEdit") !== false;

  let editable = false;
  let editDisabledReason: NoteEditDisabledReason | null = null;
  if (!isMine) {
    editDisabledReason = "not_owner";
  } else if (hasBlockingRichContent(attachments)) {
    editDisabledReason = "rich_content";
  } else if (!serverAllowEdit) {
    editDisabledReason = "not_editable";
  } else {
    editable = true;
  }

  return {
    id,
    chatMid: ctx.chatMid,
    homeId: resolvedHomeId,
    authorMid,
    authorName,
    isMine,
    text,
    createdTime,
    updatedTime,
    likeCount,
    commentCount,
    liked,
    allowComment,
    attachments,
    editable,
    editDisabledReason,
  };
}

export function parseNotePage(
  envelope: unknown,
  ctx: {
    chatMid: string;
    homeId: string;
    myMid: string;
    requestedCursor: string | null;
  },
): NotePage {
  const { result } = assertEnvelopeOk(envelope);
  if (result === null || result === undefined) {
    return { notes: [], nextCursor: null, totalCount: null };
  }
  if (!isRecord(result)) {
    throw new Error("Invalid note list result");
  }
  const homeInfo = field(result, "homeInfo");
  const totalCount = optionalNonNegInt(field(homeInfo, "postCount"));
  const rawFeeds = field(result, "feeds");
  if (rawFeeds !== undefined && rawFeeds !== null && !Array.isArray(rawFeeds)) {
    throw new Error("Invalid note feeds array");
  }
  const feeds = Array.isArray(rawFeeds) ? rawFeeds : [];
  const notes: NoteItem[] = [];
  const seen = new Set<string>();
  for (const entry of feeds) {
    const post = isRecord(entry) && "post" in entry ? entry.post : entry;
    if (!isRecord(post)) continue;
    const parsed = parseNotePost(post, ctx);
    if (seen.has(parsed.id)) continue;
    seen.add(parsed.id);
    notes.push(parsed);
  }

  let nextCursor: string | null = null;
  const scrollInfo = field(result, "scrollInfo");
  if (notes.length > 0 && isRecord(scrollInfo)) {
    const scrollPostId = field(scrollInfo, "postId");
    const scrollUpdated = field(scrollInfo, "updatedTime");
    if (scrollPostId !== undefined && scrollUpdated !== undefined) {
      const pid = validateNoteId(scrollPostId);
      const ut = nonNegInt(scrollUpdated, -1);
      if (ut < 0) {
        throw new Error("Invalid note scroll cursor");
      }
      const candidate = `${pid}:${ut}`;
      const allLoadedOnFirstPage = ctx.requestedCursor === null &&
        totalCount !== null && notes.length >= totalCount;
      if (!allLoadedOnFirstPage && candidate !== ctx.requestedCursor) {
        nextCursor = candidate;
      }
    }
  }

  return { notes, nextCursor, totalCount };
}

function parseCommentAttachments(
  contentsList: unknown,
): NoteCommentAttachments {
  let photoCount = 0;
  let stickerCount = 0;
  let otherCount = 0;
  if (!Array.isArray(contentsList)) {
    return { photoCount, stickerCount, otherCount };
  }
  for (const entry of contentsList) {
    const category = String(field(entry, "categoryId") ?? "").toLowerCase();
    if (category === "media") {
      photoCount += 1;
    } else if (category === "sticker" || category === "sticon") {
      stickerCount += 1;
    } else if (entry !== null && entry !== undefined) {
      otherCount += 1;
    }
  }
  return { photoCount, stickerCount, otherCount };
}

export function parseNoteComment(
  rawComment: unknown,
  ctx: { noteId: string; myMid: string },
): NoteComment {
  if (!isRecord(rawComment)) {
    throw new Error("Invalid note comment payload");
  }
  const rawId = nonEmptyString(field(rawComment, "commentId")) ??
    nonEmptyString(field(rawComment, "id"));
  if (!rawId || hasControlChars(rawId)) {
    throw new Error("Missing commentId in note comment");
  }
  const postId = nonEmptyString(field(rawComment, "postId")) ?? ctx.noteId;
  const { authorMid, authorName, isMine } = parseAuthor(
    field(rawComment, "userInfo"),
    ctx.myMid,
  );
  const rawText = field(rawComment, "commentText");
  const text = typeof rawText === "string" ? rawText : "";
  const createdTime = nonNegInt(field(rawComment, "createdTime"), 0);
  const attachments = parseCommentAttachments(
    field(rawComment, "contentsList"),
  );
  return {
    id: rawId,
    noteId: postId,
    authorMid,
    authorName,
    isMine,
    text,
    createdTime,
    attachments,
  };
}

export function parseCommentPage(
  envelope: unknown,
  ctx: { noteId: string; myMid: string; requestedCursor: string | null },
): CommentPage {
  const { result } = assertEnvelopeOk(envelope);
  if (result === null || result === undefined) {
    return { comments: [], nextCursor: null, totalCount: null };
  }
  if (!isRecord(result)) {
    throw new Error("Invalid note comments result");
  }
  const totalCount = optionalNonNegInt(field(result, "commentCount"));
  const rawList = field(result, "commentList");
  if (rawList !== undefined && rawList !== null && !Array.isArray(rawList)) {
    throw new Error("Invalid note commentList array");
  }
  const rows = Array.isArray(rawList) ? rawList : [];
  const comments: NoteComment[] = [];
  const seen = new Set<string>();
  for (const row of rows) {
    const parsed = parseNoteComment(row, ctx);
    if (seen.has(parsed.id)) continue;
    seen.add(parsed.id);
    comments.push(parsed);
  }
  const existNext = field(result, "existNext") === true;
  const rawScroll = field(result, "nextScrollId");
  let nextCursor: string | null = null;
  if (existNext) {
    if (typeof rawScroll === "string" && rawScroll.trim().length > 0) {
      if (hasControlChars(rawScroll)) {
        throw new Error("Invalid comment pagination cursor");
      }
      if (rawScroll !== ctx.requestedCursor) {
        nextCursor = rawScroll;
      }
    } else if (rawScroll !== undefined && rawScroll !== null) {
      throw new Error("Invalid comment pagination cursor");
    }
  }
  return { comments, nextCursor, totalCount };
}

function extractRawPost(result: unknown): Record<string, unknown> | null {
  const feed = field(result, "feed");
  const fromFeed = field(feed, "post");
  if (isRecord(fromFeed)) return fromFeed;
  const direct = field(result, "post");
  if (isRecord(direct)) return direct;
  if (isRecord(result) && isRecord(field(result, "postInfo"))) {
    return result;
  }
  return null;
}

function preservedContentsStyle(
  rawPost: Record<string, unknown>,
): Record<string, unknown> {
  const contents = field(rawPost, "contents");
  const style = field(contents, "contentsStyle");
  if (isRecord(style)) {
    return style;
  }
  return {
    textStyle: {
      textSizeMode: "NORMAL",
      backgroundColor: "#FFFFFF",
      textAnimation: "NONE",
    },
    mediaStyle: { displayType: "GRID_1_A" },
  };
}

export class NotesService {
  private token: Promise<string> | null = null;
  private otoMap = new Map<string, string>();
  private otoSynced = false;
  private otoSyncedAt = 0;
  private otoSyncInFlight: Promise<void> | null = null;

  constructor(private base: NoteBase) {}

  private myMid(): string {
    const mid = nonEmptyString(this.base.profile?.mid);
    if (!mid || !USER_MID_RE.test(mid)) {
      throw new Error("not_logged_in");
    }
    return mid;
  }

  private async channelToken(): Promise<string> {
    if (!this.token) {
      this.token = this.base.channel
        .approveChannelAndIssueChannelToken({ channelId: NOTE_CHANNEL_ID })
        .then((r) => {
          const token = nonEmptyString(r?.channelAccessToken);
          if (!token) throw new Error("Note channel token missing");
          return token;
        });
    }
    try {
      return await this.token;
    } catch (error) {
      this.token = null;
      throw error;
    }
  }

  private async requestJson(
    path: string,
    opts: {
      httpMethod: "GET" | "POST";
      lhm: "GET" | "POST";
      body?: Record<string, unknown>;
    },
  ): Promise<unknown> {
    const myMid = this.myMid();
    const token = await this.channelToken();
    const headers: Record<string, string> = {
      accept: "application/json",
      "content-type": "application/json; charset=UTF-8",
      "user-agent": this.base.request.userAgent,
      "x-line-application": this.base.request.systemType,
      "x-line-mid": myMid,
      "x-line-access": this.base.authToken ?? "",
      "x-line-channeltoken": token,
      "x-lal": "en_US",
      "x-lpv": "1",
      "x-lsr": "TH",
      "x-lhm": opts.lhm,
      "x-line-bdbtemplateversion": "v1",
      "x-line-global-config":
        "discover.enable=true; follow.enable=true; reboot.phase=scenario",
    };
    const response = await this.base.fetch(
      `https://${this.base.endpoint}${path}`,
      {
        method: opts.httpMethod,
        headers,
        body: opts.body !== undefined ? JSON.stringify(opts.body) : undefined,
        signal: AbortSignal.timeout(this.base.config.timeout),
      },
    );
    if (!response.ok) {
      this.token = null;
      throw new Error(`Note HTTP ${response.status}`);
    }
    let parsed: unknown;
    try {
      parsed = await response.json();
    } catch {
      throw new Error("Invalid note JSON response");
    }
    const code = field(parsed, "code");
    if (code === 401 || code === 405) {
      this.token = null;
    }
    return parsed;
  }

  private async syncOtoAccounts(force = false): Promise<void> {
    if (this.otoSynced && !force) return;
    if (this.otoSyncInFlight) return await this.otoSyncInFlight;
    const run = (async () => {
      const myMid = this.myMid();
      const params = new URLSearchParams({ userMid: myMid });
      const envelope = await this.requestJson(
        `/ext/note/nt/api/v57/otoaccount/sync.json?${params}`,
        { httpMethod: "GET", lhm: "GET" },
      );
      const { result } = assertEnvelopeOk(envelope);
      const updated = field(result, "updated");
      if (Array.isArray(updated)) {
        for (const entry of updated) {
          const userMid = nonEmptyString(field(entry, "userMid"));
          const groupId = nonEmptyString(field(entry, "groupId"));
          if (
            userMid && USER_MID_RE.test(userMid) &&
            groupId && OTO_GROUP_ID_RE.test(groupId)
          ) {
            this.otoMap.set(userMid, groupId);
          }
        }
      }
      const deleted = field(result, "deleted");
      if (Array.isArray(deleted)) {
        for (const entry of deleted) {
          const userMid = nonEmptyString(field(entry, "userMid"));
          if (userMid) this.otoMap.delete(userMid);
        }
      }
      this.otoSynced = true;
      this.otoSyncedAt = Date.now();
    })();
    this.otoSyncInFlight = run;
    try {
      await run;
    } finally {
      if (this.otoSyncInFlight === run) {
        this.otoSyncInFlight = null;
      }
    }
  }

  private async resolveHomeId(
    chatMid: unknown,
    opts: { chatKind?: string; createIfMissing?: boolean },
  ): Promise<{ chatMid: string; homeId: string | null }> {
    const validated = validateChatMid(chatMid, opts.chatKind);
    if (validated.kind === "group") {
      return { chatMid: validated.chatMid, homeId: validated.chatMid };
    }
    const wasSynced = this.otoSynced;
    await this.syncOtoAccounts(false);
    let homeId = this.otoMap.get(validated.chatMid) ?? null;
    if (!homeId && wasSynced && Date.now() - this.otoSyncedAt > 30_000) {
      await this.syncOtoAccounts(true);
      homeId = this.otoMap.get(validated.chatMid) ?? null;
    }
    if (!homeId && opts.createIfMissing) {
      const myMid = this.myMid();
      const params = new URLSearchParams({
        userMid: myMid,
        friendMid: validated.chatMid,
      });
      const envelope = await this.requestJson(
        `/ext/note/nt/api/v57/otoaccount/create.json?${params}`,
        {
          httpMethod: "POST",
          lhm: "POST",
          body: { userMid: myMid, friendMid: validated.chatMid },
        },
      );
      const { result } = assertEnvelopeOk(envelope);
      const created = nonEmptyString(field(result, "groupId"));
      if (!created || !OTO_GROUP_ID_RE.test(created)) {
        throw new Error("Invalid OTO note groupId response");
      }
      this.otoMap.set(validated.chatMid, created);
      homeId = created;
    }
    return { chatMid: validated.chatMid, homeId };
  }

  private async getRawPost(
    homeId: string,
    noteId: string,
  ): Promise<Record<string, unknown>> {
    const params = new URLSearchParams({
      homeId,
      postId: noteId,
      sourceType: "TALKROOM",
      likeLimit: "0",
      commentLimit: "0",
    });
    const envelope = await this.requestJson(
      `/ext/note/nt/api/v57/post/get.json?${params}`,
      { httpMethod: "GET", lhm: "GET" },
    );
    const { result } = assertEnvelopeOk(envelope);
    const rawPost = extractRawPost(result);
    if (!rawPost) {
      throw new Error("note_not_found");
    }
    return rawPost;
  }

  async list(
    chatMid: unknown,
    cursor?: unknown,
    chatKind?: string,
  ): Promise<NotePage> {
    const parsedCursor = parseNoteCursor(cursor);
    const requestedCursor = parsedCursor
      ? `${parsedCursor.postId}:${parsedCursor.updatedTime}`
      : null;
    const { chatMid: validMid, homeId } = await this.resolveHomeId(chatMid, {
      chatKind,
      createIfMissing: false,
    });
    if (!homeId) {
      return { notes: [], nextCursor: null, totalCount: 0 };
    }
    const query: Record<string, string> = {
      homeId,
      sourceType: "TALKROOM",
      likeLimit: "0",
      commentLimit: "0",
    };
    if (parsedCursor) {
      query.postId = parsedCursor.postId;
      query.updatedTime = parsedCursor.updatedTime;
    }
    const params = new URLSearchParams(query);
    const envelope = await this.requestJson(
      `/ext/note/nt/api/v57/post/list.json?${params}`,
      { httpMethod: "GET", lhm: "GET" },
    );
    return parseNotePage(envelope, {
      chatMid: validMid,
      homeId,
      myMid: this.myMid(),
      requestedCursor,
    });
  }

  async get(
    chatMid: unknown,
    noteId: unknown,
    chatKind?: string,
  ): Promise<NoteItem> {
    const validNoteId = validateNoteId(noteId);
    const { chatMid: validMid, homeId } = await this.resolveHomeId(chatMid, {
      chatKind,
      createIfMissing: false,
    });
    if (!homeId) {
      throw new Error("note_not_found");
    }
    const rawPost = await this.getRawPost(homeId, validNoteId);
    return parseNotePost(rawPost, {
      chatMid: validMid,
      homeId,
      myMid: this.myMid(),
    });
  }

  async create(
    chatMid: unknown,
    text: unknown,
    chatKind?: string,
  ): Promise<NoteItem> {
    const validText = validateNoteText(text);
    const { chatMid: validMid, homeId } = await this.resolveHomeId(chatMid, {
      chatKind,
      createIfMissing: true,
    });
    if (!homeId) {
      throw new Error("notes_unsupported_chat");
    }
    const params = new URLSearchParams({
      homeId,
      sourceType: "TALKROOM",
    });
    const body = {
      postInfo: {
        readPermission: {
          type: "FRIEND",
          gids: [],
        },
      },
      contents: {
        contentsStyle: {
          textStyle: {
            textSizeMode: "NORMAL",
            backgroundColor: "#FFFFFF",
            textAnimation: "NONE",
          },
          mediaStyle: { displayType: "GRID_1_A" },
        },
        stickers: [],
        locations: [],
        media: [],
        text: validText,
      },
    };
    const envelope = await this.requestJson(
      `/ext/note/nt/api/v57/post/create.json?${params}`,
      { httpMethod: "POST", lhm: "POST", body },
    );
    const { result } = assertEnvelopeOk(envelope);
    const rawPost = extractRawPost(result);
    if (rawPost) {
      return parseNotePost(rawPost, {
        chatMid: validMid,
        homeId,
        myMid: this.myMid(),
      });
    }
    const fallbackId = field(result, "postId") ??
      field(field(result, "postInfo"), "postId");
    if (fallbackId !== undefined) {
      const createdId = validateNoteId(fallbackId);
      const fetched = await this.getRawPost(homeId, createdId);
      return parseNotePost(fetched, {
        chatMid: validMid,
        homeId,
        myMid: this.myMid(),
      });
    }
    throw new Error("Invalid create note response");
  }

  async update(
    chatMid: unknown,
    noteId: unknown,
    text: unknown,
    chatKind?: string,
  ): Promise<NoteItem> {
    const validNoteId = validateNoteId(noteId);
    const validText = validateNoteText(text);
    const { chatMid: validMid, homeId } = await this.resolveHomeId(chatMid, {
      chatKind,
      createIfMissing: false,
    });
    if (!homeId) {
      throw new Error("note_not_found");
    }
    const myMid = this.myMid();
    const existingRaw = await this.getRawPost(homeId, validNoteId);
    const existing = parseNotePost(existingRaw, {
      chatMid: validMid,
      homeId,
      myMid,
    });
    if (!existing.isMine) {
      throw new Error("note_not_owner");
    }
    if (!existing.editable) {
      throw new Error(
        existing.editDisabledReason === "rich_content"
          ? "note_rich_edit_unsupported"
          : "note_edit_not_allowed",
      );
    }

    const params = new URLSearchParams({
      homeId,
      sourceType: "TALKROOM",
    });
    const body = {
      postInfo: {
        postId: validNoteId,
        editableContents: ["ALL"],
        readPermission: {
          homeID: homeId,
        },
      },
      contents: {
        sticonMetas: [],
        contentsStyle: preservedContentsStyle(existingRaw),
        stickers: [],
        textMeta: [],
        locations: [],
        media: [],
        text: validText,
      },
    };
    const envelope = await this.requestJson(
      `/ext/note/nt/api/v57/post/update.json?${params}`,
      { httpMethod: "POST", lhm: "POST", body },
    );
    const { result } = assertEnvelopeOk(envelope);
    const rawPost = extractRawPost(result);
    if (rawPost) {
      return parseNotePost(rawPost, {
        chatMid: validMid,
        homeId,
        myMid,
      });
    }
    const fetched = await this.getRawPost(homeId, validNoteId);
    return parseNotePost(fetched, {
      chatMid: validMid,
      homeId,
      myMid,
    });
  }

  async delete(
    chatMid: unknown,
    noteId: unknown,
    chatKind?: string,
  ): Promise<DeleteNoteResult> {
    const validNoteId = validateNoteId(noteId);
    const { chatMid: validMid, homeId } = await this.resolveHomeId(chatMid, {
      chatKind,
      createIfMissing: false,
    });
    if (!homeId) {
      throw new Error("note_not_found");
    }
    const myMid = this.myMid();
    const existingRaw = await this.getRawPost(homeId, validNoteId);
    const existing = parseNotePost(existingRaw, {
      chatMid: validMid,
      homeId,
      myMid,
    });
    if (!existing.isMine) {
      throw new Error("note_not_owner");
    }

    const params = new URLSearchParams({
      homeId,
      postId: validNoteId,
    });
    const envelope = await this.requestJson(
      `/ext/note/nt/api/v57/post/delete.json?${params}`,
      { httpMethod: "POST", lhm: "GET" },
    );
    assertEnvelopeOk(envelope);
    return { deleted: true, chatMid: validMid, noteId: validNoteId };
  }

  async comments(
    chatMid: unknown,
    noteId: unknown,
    cursor?: unknown,
    chatKind?: string,
  ): Promise<CommentPage> {
    const validNoteId = validateNoteId(noteId);
    const requestedCursor = parseCommentCursor(cursor);
    const { homeId } = await this.resolveHomeId(chatMid, {
      chatKind,
      createIfMissing: false,
    });
    if (!homeId) {
      throw new Error("note_not_found");
    }
    const query: Record<string, string> = {
      homeId,
      contentId: validNoteId,
      limit: "20",
    };
    if (requestedCursor) {
      query.scrollId = requestedCursor;
    }
    const params = new URLSearchParams(query);
    const envelope = await this.requestJson(
      `/ext/note/nt/api/v57/comment/getList.json?${params}`,
      { httpMethod: "GET", lhm: "GET" },
    );
    return parseCommentPage(envelope, {
      noteId: validNoteId,
      myMid: this.myMid(),
      requestedCursor,
    });
  }

  async comment(
    chatMid: unknown,
    noteId: unknown,
    text: unknown,
    chatKind?: string,
  ): Promise<CreateNoteCommentResult> {
    const validNoteId = validateNoteId(noteId);
    const validText = validateNoteText(text);
    const { chatMid: validMid, homeId } = await this.resolveHomeId(chatMid, {
      chatKind,
      createIfMissing: false,
    });
    if (!homeId) {
      throw new Error("note_not_found");
    }
    const params = new URLSearchParams({
      homeId,
      sourceType: "TALKROOM",
    });
    const envelope = await this.requestJson(
      `/ext/note/nt/api/v57/comment/create.json?${params}`,
      {
        httpMethod: "POST",
        lhm: "POST",
        body: {
          contentId: validNoteId,
          commentText: validText,
          contentsList: [],
        },
      },
    );
    const { result } = assertEnvelopeOk(envelope);
    const rawComment = isRecord(field(result, "comment"))
      ? field(result, "comment")
      : (isRecord(result) && nonEmptyString(field(result, "commentId"))
        ? result
        : null);
    const comment = rawComment
      ? parseNoteComment(rawComment, {
        noteId: validNoteId,
        myMid: this.myMid(),
      })
      : null;
    return { comment, chatMid: validMid, noteId: validNoteId };
  }
}

const services = new WeakMap<NoteBase, NotesService>();

export function notesService(base: NoteBase): NotesService {
  const existing = services.get(base);
  if (existing) return existing;
  const service = new NotesService(base);
  services.set(base, service);
  return service;
}

export async function handleNoteCommand(
  id: number | string | null,
  method: NoteCommandMethod,
  params: Record<string, unknown>,
  ctx: NoteCommandContext,
): Promise<void> {
  const client = ctx.getClient();
  if (!client) {
    ctx.fail(id, "not_logged_in");
    return;
  }
  const chatMid = params.chatMid;
  const chatKind = typeof chatMid === "string"
    ? ctx.contactIndex.get(chatMid.trim())?.kind
    : undefined;
  const service = notesService(client.base);
  try {
    switch (method) {
      case "list_notes":
        ctx.ok(id, await service.list(chatMid, params.cursor, chatKind));
        return;
      case "get_note":
        ctx.ok(id, await service.get(chatMid, params.noteId, chatKind));
        return;
      case "create_note":
        ctx.ok(id, await service.create(chatMid, params.text, chatKind));
        return;
      case "update_note":
        ctx.ok(
          id,
          await service.update(chatMid, params.noteId, params.text, chatKind),
        );
        return;
      case "delete_note":
        ctx.ok(id, await service.delete(chatMid, params.noteId, chatKind));
        return;
      case "list_note_comments":
        ctx.ok(
          id,
          await service.comments(
            chatMid,
            params.noteId,
            params.cursor,
            chatKind,
          ),
        );
        return;
      case "create_note_comment":
        ctx.ok(
          id,
          await service.comment(chatMid, params.noteId, params.text, chatKind),
        );
        return;
      default: {
        const _exhaustive: never = method;
        return _exhaustive;
      }
    }
  } catch (error) {
    ctx.fail(id, error instanceof Error ? error.message : String(error));
  }
}
