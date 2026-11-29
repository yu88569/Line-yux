import {
  assertEquals,
  assertMatch,
  assertRejects,
  assertThrows,
} from "@std/assert";
import { BaseClient } from "@evex/linejs/base";
import { Protocols, Thrift } from "@evex/linejs/thrift";
import {
  handleNoteCommand,
  NotesService,
  parseCommentCursor,
  parseCommentPage,
  parseNoteCursor,
  parseNotePage,
  parseNotePost,
  validateChatMid,
  validateNoteId,
  validateNoteText,
} from "../src/notes.ts";

const MY_MID = `u${"a".repeat(32)}`;
const OTHER_MID = `u${"b".repeat(32)}`;
const BOT_MID = `u${"c".repeat(32)}`;
const GROUP_MID = `c${"1".repeat(32)}`;
const OTO_GROUP_ID = `o${"9".repeat(32)}`;
const ROOM_MID = `r${"2".repeat(32)}`;

function makeChannelTokenResponse(token = "test-note-channel-token"): Response {
  const thrift = new Thrift();
  const bytes = thrift.writeThrift(
    [[12, 0, [[11, 5, token]]]],
    "approveChannelAndIssueChannelToken",
    Protocols[4],
  );
  bytes[1] = 0x41;
  return new Response(new Uint8Array(bytes).buffer);
}

function makeRawPost(opts: {
  postId?: string;
  homeId?: string;
  authorMid?: string | null;
  writerMid?: string | null;
  nickname?: string;
  text?: string;
  allowEdit?: boolean;
  allowComment?: boolean;
  commentCount?: number;
  likeCount?: number;
  liked?: boolean;
  createdTime?: number;
  updatedTime?: number;
  contents?: Record<string, unknown>;
  additionalContents?: Record<string, unknown>;
  groupType?: "GROUP" | "OTOGROUP";
} = {}): Record<string, unknown> {
  const postId = opts.postId ?? "1172386000547118214";
  const homeId = opts.homeId ?? GROUP_MID;
  const userInfo: Record<string, unknown> = {
    nickname: opts.nickname ?? "Alice",
    userValid: true,
  };
  if (opts.authorMid !== null) {
    userInfo.mid = opts.authorMid ?? MY_MID;
  }
  if (opts.writerMid !== undefined && opts.writerMid !== null) {
    userInfo.writerMid = opts.writerMid;
  } else if (opts.authorMid !== null) {
    userInfo.writerMid = opts.authorMid ?? MY_MID;
  }
  const contents: Record<string, unknown> = opts.contents ?? {
    text: opts.text ?? "สวัสดีโน้ต\nhttps://example.com/docs",
  };
  const post: Record<string, unknown> = {
    userInfo,
    postInfo: {
      homeId,
      postId,
      status: "NORMAL",
      likeCount: opts.likeCount ?? 0,
      commentCount: opts.commentCount ?? 0,
      liked: opts.liked ?? false,
      readPermission: { type: "FRIEND", gids: null, count: 0 },
      allowComment: opts.allowComment ?? true,
      allowEdit: opts.allowEdit ?? true,
      editableContents: ["ALL"],
      groupHome: {
        groupId: homeId,
        groupType: opts.groupType ?? "GROUP",
      },
      createdTime: opts.createdTime ?? 1700000000000,
      updatedTime: opts.updatedTime ?? 1700000005000,
    },
    contents,
  };
  if (opts.additionalContents) {
    post.additionalContents = opts.additionalContents;
  }
  return post;
}

function makeFakeBase(
  handler: (
    req: Request,
    url: URL,
    bodyText: string,
  ) => Promise<Response> | Response,
) {
  const requests: Array<{ req: Request; url: URL; bodyText: string }> = [];
  const base = new BaseClient({
    device: "ANDROIDSECONDARY",
    fetch: async (input) => {
      const req = new Request(input);
      const bodyText = await req.clone().text();
      const url = new URL(req.url);
      requests.push({ req, url, bodyText });
      if (!url.pathname.startsWith("/ext/note/nt/")) {
        return makeChannelTokenResponse();
      }
      return await handler(req, url, bodyText);
    },
  });
  base.authToken = "test-auth-token";
  base.profile = { mid: MY_MID } as unknown as BaseClient["profile"];
  return { base, requests };
}

Deno.test("boundary validators accept groups and human DMs and reject bots, rooms, and bad inputs", () => {
  assertEquals(validateChatMid(GROUP_MID, "group"), {
    kind: "group",
    chatMid: GROUP_MID,
  });
  assertEquals(validateChatMid(OTHER_MID, "dm"), {
    kind: "dm",
    chatMid: OTHER_MID,
  });
  assertThrows(
    () => validateChatMid(BOT_MID, "bot"),
    Error,
    "notes_unsupported_chat",
  );
  assertThrows(
    () => validateChatMid(ROOM_MID, "group"),
    Error,
    "notes_unsupported_chat",
  );
  assertThrows(
    () => validateChatMid("not-a-mid"),
    Error,
    "notes_unsupported_chat",
  );

  assertEquals(validateNoteId("1172386000547118214"), "1172386000547118214");
  assertThrows(() => validateNoteId("../bad"), Error, "invalid_note_id");
  assertThrows(() => validateNoteId(""), Error, "invalid_note_id");

  assertEquals(validateNoteText("บรรทัด 1\nบรรทัด 2"), "บรรทัด 1\nบรรทัด 2");
  assertThrows(() => validateNoteText("   \n\t "), Error, "note_text_empty");

  assertEquals(parseNoteCursor(null), null);
  assertEquals(parseNoteCursor("12345:1700000000000"), {
    postId: "12345",
    updatedTime: "1700000000000",
  });
  assertThrows(
    () => parseNoteCursor("bad-cursor"),
    Error,
    "invalid_note_cursor",
  );

  assertEquals(parseCommentCursor(undefined), null);
  assertEquals(parseCommentCursor("scroll_abc_123"), "scroll_abc_123");
  assertThrows(
    () => parseCommentCursor("bad\ncursor"),
    Error,
    "invalid_comment_cursor",
  );
});

Deno.test("parseNotePost enforces strict ownership even when server allowEdit is true and protects rich content", () => {
  const other = parseNotePost(
    makeRawPost({ authorMid: OTHER_MID, allowEdit: true }),
    { chatMid: GROUP_MID, homeId: GROUP_MID, myMid: MY_MID },
  );
  assertEquals(other.isMine, false);
  assertEquals(other.editable, false);
  assertEquals(other.editDisabledReason, "not_owner");

  const unknownAuthor = parseNotePost(
    makeRawPost({ authorMid: null, allowEdit: true }),
    { chatMid: GROUP_MID, homeId: GROUP_MID, myMid: MY_MID },
  );
  assertEquals(unknownAuthor.authorMid, null);
  assertEquals(unknownAuthor.isMine, false);
  assertEquals(unknownAuthor.editable, false);
  assertEquals(unknownAuthor.editDisabledReason, "not_owner");

  const mismatchedWriter = parseNotePost(
    makeRawPost({ authorMid: MY_MID, writerMid: OTHER_MID, allowEdit: true }),
    { chatMid: GROUP_MID, homeId: GROUP_MID, myMid: MY_MID },
  );
  assertEquals(mismatchedWriter.isMine, false);
  assertEquals(mismatchedWriter.editable, false);

  const ownPlain = parseNotePost(
    makeRawPost({
      authorMid: MY_MID,
      text: "โน้ตทดสอบ https://line.me",
      additionalContents: {
        title: "LINE",
        url: { type: "WEB", targetUrl: "https://line.me" },
      },
    }),
    { chatMid: GROUP_MID, homeId: GROUP_MID, myMid: MY_MID },
  );
  assertEquals(ownPlain.isMine, true);
  assertEquals(ownPlain.editable, true);
  assertEquals(ownPlain.editDisabledReason, null);
  assertEquals(ownPlain.attachments.hasLinkPreview, true);
  assertEquals(ownPlain.attachments.linkTitle, "LINE");
  assertEquals(ownPlain.attachments.linkUrl, "https://line.me/");

  const ownPhoto = parseNotePost(
    makeRawPost({
      authorMid: MY_MID,
      contents: {
        media: [{
          type: "PHOTO",
          objectId: "obj1",
          serviceName: "privnote",
          obsNamespace: "post",
        }],
      },
    }),
    { chatMid: GROUP_MID, homeId: GROUP_MID, myMid: MY_MID },
  );
  assertEquals(ownPhoto.isMine, true);
  assertEquals(ownPhoto.editable, false);
  assertEquals(ownPhoto.editDisabledReason, "rich_content");
  assertEquals(ownPhoto.attachments.photoCount, 1);

  const ownStickerAndLocation = parseNotePost(
    makeRawPost({
      authorMid: MY_MID,
      contents: {
        text: "with extras",
        stickers: [{ id: "1" }],
        locations: [{ latitude: 13.7, longitude: 100.5, name: "BKK" }],
        textMeta: [{ start: 0, end: 4 }],
      },
    }),
    { chatMid: GROUP_MID, homeId: GROUP_MID, myMid: MY_MID },
  );
  assertEquals(ownStickerAndLocation.editable, false);
  assertEquals(ownStickerAndLocation.editDisabledReason, "rich_content");
  assertEquals(ownStickerAndLocation.attachments.stickerCount, 1);
  assertEquals(ownStickerAndLocation.attachments.locationCount, 1);
  assertEquals(ownStickerAndLocation.attachments.hasOtherRichContent, true);
});

Deno.test("parseNotePage handles omitted feeds, single-page scrollInfo suppression, pagination, and cursor loops", () => {
  const emptyOmitted = parseNotePage(
    { code: 0, message: "success", result: { homeInfo: { postCount: 0 } } },
    {
      chatMid: GROUP_MID,
      homeId: GROUP_MID,
      myMid: MY_MID,
      requestedCursor: null,
    },
  );
  assertEquals(emptyOmitted, { notes: [], nextCursor: null, totalCount: 0 });

  const endOfPages = parseNotePage(
    { code: 0, message: "success", result: {} },
    {
      chatMid: GROUP_MID,
      homeId: GROUP_MID,
      myMid: MY_MID,
      requestedCursor: "111:1700000000000",
    },
  );
  assertEquals(endOfPages, { notes: [], nextCursor: null, totalCount: null });

  const singlePageWithScrollInfo = parseNotePage(
    {
      code: 0,
      message: "success",
      result: {
        homeInfo: { postCount: 1 },
        scrollInfo: {
          postId: "1172386000547118214",
          updatedTime: 1700000005000,
        },
        feeds: [{ post: makeRawPost({ postId: "1172386000547118214" }) }],
      },
    },
    {
      chatMid: GROUP_MID,
      homeId: GROUP_MID,
      myMid: MY_MID,
      requestedCursor: null,
    },
  );
  assertEquals(singlePageWithScrollInfo.notes.length, 1);
  assertEquals(singlePageWithScrollInfo.nextCursor, null);

  const multiPage = parseNotePage(
    {
      code: 0,
      message: "success",
      result: {
        homeInfo: { postCount: 12 },
        scrollInfo: {
          postId: "1172386000547118214",
          updatedTime: 1700000005000,
        },
        feeds: [{ post: makeRawPost({ postId: "1172386000547118214" }) }],
      },
    },
    {
      chatMid: GROUP_MID,
      homeId: GROUP_MID,
      myMid: MY_MID,
      requestedCursor: null,
    },
  );
  assertEquals(multiPage.nextCursor, "1172386000547118214:1700000005000");

  const repeatedCursor = parseNotePage(
    {
      code: 0,
      message: "success",
      result: {
        homeInfo: { postCount: 12 },
        scrollInfo: {
          postId: "1172386000547118214",
          updatedTime: 1700000005000,
        },
        feeds: [{ post: makeRawPost({ postId: "1172386000547118214" }) }],
      },
    },
    {
      chatMid: GROUP_MID,
      homeId: GROUP_MID,
      myMid: MY_MID,
      requestedCursor: "1172386000547118214:1700000005000",
    },
  );
  assertEquals(repeatedCursor.nextCursor, null);

  assertThrows(
    () =>
      parseNotePage(
        { code: 403, message: "You don't have permission", result: null },
        {
          chatMid: GROUP_MID,
          homeId: GROUP_MID,
          myMid: MY_MID,
          requestedCursor: null,
        },
      ),
    Error,
    "Note service error 403",
  );
});

Deno.test("parseCommentPage parses attachment-only comments and strict existNext pagination", () => {
  const page = parseCommentPage(
    {
      code: 0,
      message: "success",
      result: {
        existNext: true,
        existPrev: false,
        commentCount: 2,
        nextScrollId: "cursor-page-2",
        commentList: [
          {
            commentId: "cmt-1",
            postId: "1163765660116062231",
            commentText: "",
            contentsList: [
              {
                categoryId: "media",
                extData: { type: "PHOTO", objectId: "obj-cmt-1" },
              },
            ],
            userInfo: { mid: OTHER_MID, nickname: "Bob", writerMid: OTHER_MID },
            createdTime: 1700000001000,
          },
          {
            commentId: "cmt-2",
            postId: "1163765660116062231",
            commentText: "ขอบคุณครับ",
            contentsList: [{ categoryId: "sticker", extData: { id: "10" } }],
            userInfo: { mid: MY_MID, nickname: "Me", writerMid: MY_MID },
            createdTime: 1700000002000,
          },
        ],
      },
    },
    { noteId: "1163765660116062231", myMid: MY_MID, requestedCursor: null },
  );
  assertEquals(page.comments.length, 2);
  assertEquals(page.comments[0].text, "");
  assertEquals(page.comments[0].attachments, {
    photoCount: 1,
    stickerCount: 0,
    otherCount: 0,
  });
  assertEquals(page.comments[0].isMine, false);
  assertEquals(page.comments[1].text, "ขอบคุณครับ");
  assertEquals(page.comments[1].attachments, {
    photoCount: 0,
    stickerCount: 1,
    otherCount: 0,
  });
  assertEquals(page.comments[1].isMine, true);
  assertEquals(page.nextCursor, "cursor-page-2");

  const finalPage = parseCommentPage(
    {
      code: 0,
      result: {
        existNext: false,
        commentCount: 2,
        nextScrollId: "stale-should-be-ignored",
        commentList: [],
      },
    },
    {
      noteId: "1163765660116062231",
      myMid: MY_MID,
      requestedCursor: "cursor-page-2",
    },
  );
  assertEquals(finalPage.nextCursor, null);
});

Deno.test("1:1 DM list avoids creating OTO account; create creates OTO account and posts with TALKROOM + FRIEND", async () => {
  let otoCreated = false;
  const { base, requests } = makeFakeBase((req, url, bodyText) => {
    if (url.pathname === "/ext/note/nt/api/v57/otoaccount/sync.json") {
      return Response.json({
        code: 0,
        message: "success",
        result: { updated: [], deleted: [] },
      });
    }
    if (url.pathname === "/ext/note/nt/api/v57/otoaccount/create.json") {
      otoCreated = true;
      assertEquals(req.method, "POST");
      assertEquals(url.searchParams.get("userMid"), MY_MID);
      assertEquals(url.searchParams.get("friendMid"), OTHER_MID);
      assertEquals(JSON.parse(bodyText), {
        userMid: MY_MID,
        friendMid: OTHER_MID,
      });
      return Response.json({
        code: 0,
        message: "success",
        result: { groupId: OTO_GROUP_ID },
      });
    }
    if (url.pathname === "/ext/note/nt/api/v57/post/create.json") {
      assertEquals(url.searchParams.get("homeId"), OTO_GROUP_ID);
      assertEquals(url.searchParams.get("sourceType"), "TALKROOM");
      const parsed = JSON.parse(bodyText);
      assertEquals(parsed.postInfo.readPermission, {
        type: "FRIEND",
        gids: [],
      });
      assertEquals(parsed.contents.text, "โน้ตส่วนตัว");
      return Response.json({
        code: 0,
        message: "success",
        result: {
          feed: {
            post: makeRawPost({
              postId: "9001",
              homeId: OTO_GROUP_ID,
              text: "โน้ตส่วนตัว",
              groupType: "OTOGROUP",
            }),
          },
        },
      });
    }
    return new Response("unexpected", { status: 500 });
  });

  const service = new NotesService(base);
  const emptyList = await service.list(OTHER_MID, undefined, "dm");
  assertEquals(emptyList, { notes: [], nextCursor: null, totalCount: 0 });
  assertEquals(otoCreated, false);

  const created = await service.create(OTHER_MID, "โน้ตส่วนตัว", "dm");
  assertEquals(otoCreated, true);
  assertEquals(created.id, "9001");
  assertEquals(created.chatMid, OTHER_MID);
  assertEquals(created.homeId, OTO_GROUP_ID);
  assertEquals(created.text, "โน้ตส่วนตัว");
  assertEquals(
    requests.some((r) =>
      r.url.pathname === "/ext/note/nt/api/v57/post/create.json"
    ),
    true,
  );
});

Deno.test("update/delete enforce ownership and rich-content protection before sending any write request", async () => {
  const posts = new Map<string, Record<string, unknown>>([
    [
      "101",
      makeRawPost({ postId: "101", authorMid: MY_MID, text: "old text" }),
    ],
    [
      "102",
      makeRawPost({
        postId: "102",
        authorMid: MY_MID,
        contents: {
          text: "with photo",
          media: [{ type: "PHOTO", objectId: "p1" }],
        },
      }),
    ],
    [
      "103",
      makeRawPost({ postId: "103", authorMid: OTHER_MID, allowEdit: true }),
    ],
    ["104", makeRawPost({ postId: "104", authorMid: null, allowEdit: true })],
  ]);
  const writePaths: string[] = [];
  const { base } = makeFakeBase((_req, url, bodyText) => {
    if (url.pathname === "/ext/note/nt/api/v57/post/get.json") {
      const pid = url.searchParams.get("postId") ?? "";
      const post = posts.get(pid);
      if (!post) {
        return Response.json({ code: 404, message: "not found", result: null });
      }
      return Response.json({
        code: 0,
        message: "success",
        result: { feed: { post } },
      });
    }
    if (url.pathname === "/ext/note/nt/api/v57/post/update.json") {
      writePaths.push(url.pathname);
      assertEquals(url.searchParams.get("sourceType"), "TALKROOM");
      const parsed = JSON.parse(bodyText);
      assertEquals(parsed.postInfo.postId, "101");
      assertEquals(parsed.postInfo.readPermission, { homeID: GROUP_MID });
      assertEquals(parsed.contents.text, "updated text");
      return Response.json({
        code: 0,
        message: "success",
        result: {
          feed: {
            post: makeRawPost({
              postId: "101",
              authorMid: MY_MID,
              text: "updated text",
            }),
          },
        },
      });
    }
    if (url.pathname === "/ext/note/nt/api/v57/post/delete.json") {
      writePaths.push(url.pathname);
      assertEquals(url.searchParams.get("homeId"), GROUP_MID);
      assertEquals(url.searchParams.get("postId"), "101");
      return Response.json({ code: 0, message: "success", result: {} });
    }
    return new Response("unexpected", { status: 500 });
  });

  const service = new NotesService(base);
  await assertRejects(
    () => service.update(GROUP_MID, "102", "trying to edit photo note"),
    Error,
    "note_rich_edit_unsupported",
  );
  await assertRejects(
    () => service.update(GROUP_MID, "103", "hijack"),
    Error,
    "note_not_owner",
  );
  await assertRejects(
    () => service.update(GROUP_MID, "104", "unknown author"),
    Error,
    "note_not_owner",
  );
  await assertRejects(
    () => service.delete(GROUP_MID, "103"),
    Error,
    "note_not_owner",
  );
  await assertRejects(
    () => service.delete(GROUP_MID, "104"),
    Error,
    "note_not_owner",
  );
  assertEquals(writePaths, []);

  const updated = await service.update(GROUP_MID, "101", "updated text");
  assertEquals(updated.text, "updated text");
  const deleted = await service.delete(GROUP_MID, "101");
  assertEquals(deleted, { deleted: true, chatMid: GROUP_MID, noteId: "101" });
  assertEquals(writePaths, [
    "/ext/note/nt/api/v57/post/update.json",
    "/ext/note/nt/api/v57/post/delete.json",
  ]);
});

Deno.test("write timeouts perform strictly one network write call without automatic retry", async () => {
  for (const op of ["create", "update", "delete", "comment"] as const) {
    let writeAttempts = 0;
    const { base } = makeFakeBase((_req, url) => {
      if (url.pathname === "/ext/note/nt/api/v57/post/get.json") {
        return Response.json({
          code: 0,
          result: {
            feed: { post: makeRawPost({ postId: "201", authorMid: MY_MID }) },
          },
        });
      }
      writeAttempts += 1;
      throw new DOMException("The operation timed out.", "TimeoutError");
    });
    const service = new NotesService(base);
    await assertRejects(async () => {
      if (op === "create") await service.create(GROUP_MID, "hello");
      if (op === "update") await service.update(GROUP_MID, "201", "edited");
      if (op === "delete") await service.delete(GROUP_MID, "201");
      if (op === "comment") await service.comment(GROUP_MID, "201", "nice");
    });
    assertEquals(writeAttempts, 1, `expected single write attempt for ${op}`);
  }
});

Deno.test("comments use /ext/note/nt/api/v57 endpoints and handleNoteCommand enforces session and chat kind", async () => {
  const replies: Array<
    { id: number | string | null; ok: boolean; payload: unknown }
  > = [];
  const ok = (id: number | string | null, result?: unknown) =>
    replies.push({ id, ok: true, payload: result });
  const fail = (id: number | string | null, error: string) =>
    replies.push({ id, ok: false, payload: error });
  const contacts = new Map<string, { kind: string }>([
    [BOT_MID, { kind: "bot" }],
    [GROUP_MID, { kind: "group" }],
  ]);

  await handleNoteCommand(1, "list_notes", { chatMid: GROUP_MID }, {
    getClient: () => null,
    contactIndex: contacts,
    ok,
    fail,
  });
  assertEquals(replies.pop(), { id: 1, ok: false, payload: "not_logged_in" });

  const { base, requests } = makeFakeBase((_req, url, bodyText) => {
    if (url.pathname === "/ext/note/nt/api/v57/comment/getList.json") {
      assertEquals(url.searchParams.get("homeId"), GROUP_MID);
      assertEquals(url.searchParams.get("contentId"), "301");
      return Response.json({
        code: 0,
        result: {
          existNext: false,
          commentCount: 1,
          nextScrollId: null,
          commentList: [{
            commentId: "c-1",
            postId: "301",
            commentText: "hello comment",
            userInfo: { mid: MY_MID, nickname: "Me" },
            createdTime: 1700000010000,
          }],
        },
      });
    }
    if (url.pathname === "/ext/note/nt/api/v57/comment/create.json") {
      assertEquals(url.searchParams.get("homeId"), GROUP_MID);
      assertEquals(url.searchParams.get("sourceType"), "TALKROOM");
      assertEquals(JSON.parse(bodyText), {
        contentId: "301",
        commentText: "reply text",
        contentsList: [],
      });
      return Response.json({
        code: 0,
        result: {
          comment: {
            commentId: "c-2",
            postId: "301",
            commentText: "reply text",
            userInfo: { mid: MY_MID, nickname: "Me" },
            createdTime: 1700000011000,
          },
        },
      });
    }
    return new Response("unexpected", { status: 500 });
  });

  const ctx = {
    getClient: () => ({ base }),
    contactIndex: contacts,
    ok,
    fail,
  };

  await handleNoteCommand(2, "list_notes", { chatMid: BOT_MID }, ctx);
  assertEquals(replies.pop(), {
    id: 2,
    ok: false,
    payload: "notes_unsupported_chat",
  });

  await handleNoteCommand(
    3,
    "list_note_comments",
    { chatMid: GROUP_MID, noteId: "301" },
    ctx,
  );
  const cmtListReply = replies.pop()!;
  assertEquals(cmtListReply.ok, true);
  assertEquals(
    (cmtListReply.payload as { comments: Array<{ id: string }> }).comments[0]
      .id,
    "c-1",
  );

  await handleNoteCommand(
    4,
    "create_note_comment",
    { chatMid: GROUP_MID, noteId: "301", text: "reply text" },
    ctx,
  );
  const cmtCreateReply = replies.pop()!;
  assertEquals(cmtCreateReply.ok, true);
  assertEquals(
    (cmtCreateReply.payload as { comment: { id: string } }).comment.id,
    "c-2",
  );

  const noteRequests = requests.filter((r) =>
    r.url.pathname.startsWith("/ext/note/nt/")
  );
  assertEquals(noteRequests.length, 2);
  for (const r of noteRequests) {
    assertMatch(r.url.pathname, /^\/ext\/note\/nt\/api\/v57\/comment\//);
    assertEquals(r.req.headers.get("accept"), "application/json");
    assertEquals(
      r.req.headers.get("x-line-channeltoken"),
      "test-note-channel-token",
    );
  }
});
