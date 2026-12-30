// The listening rooms' relay: joins the host's Geng-fi and its guests', who both connect out to it.
// Its address never changes, so a room can be joined the moment it opens (a Cloudflare quick tunnel
// gets a new name each time, which may take many minutes to work).
//
//   /host/<room>        the host waits here; told {"guest":"<id>"} when somebody comes
//   /host/<room>/<id>   the host's end of that guest's connection
//   /room/<room>        a guest
//
// Nothing is stored or logged, and messages are passed on unread: the host checks each guest's key.
// A room's name is the hash of a secret only its host has, so nobody can take its place.
//
// One object serves every room: awake all day it stays within the free plan's daily duration, which
// an object per room would not. Asleep (nobody listening together), it costs nothing.
import { DurableObject } from "cloudflare:workers";

const PATH = /^\/(host|room)\/relay-([0-9a-f]{32})(?:\/([0-9a-f]{32}))?$/;
const MAX_GUESTS = 20;
const MAX_MESSAGE = 64 * 1024;
/** What a guest may say before the host's end is there: its `hello`. */
const MAX_WAITING = 4;
/** Messages one connection may send in ten seconds (a guest who leads the music: 400). */
const MAX_IN_TEN_SECS = 600;

const refuse = (status, why) => new Response(why, { status });

async function sha256(text) {
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(hash)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export default {
  async fetch(request, env) {
    const [, side, room, id] = PATH.exec(new URL(request.url).pathname) ?? [];
    if (!side || (side === "room" && id)) return refuse(404, "nothing here");
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") return refuse(426, "WebSocket only");
    if (side === "host") {
      const secret = request.headers.get("X-Room-Secret") ?? "";
      if (secret.length > 128 || (await sha256(secret)).slice(0, 32) !== room) return refuse(403, "not your room");
    }
    return env.ROOMS.get(env.ROOMS.idFromName("all"), { locationHint: "weur" }).fetch(request);
  },
};

export class Rooms extends DurableObject {
  /** Messages of guests whose host's end isn't there yet. */
  waiting = new Map();
  /** How much each connection said lately. */
  said = new WeakMap();

  async fetch(request) {
    const [, side, room, id] = PATH.exec(new URL(request.url).pathname);
    if (side === "room") return this.guest(room);
    return id ? this.hostEnd(room, id) : this.host(room);
  }

  accept(kind, room, id, tags) {
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server, tags);
    server.serializeAttachment({ kind, room, id });
    return { server, response: new Response(null, { status: 101, webSocket: client }) };
  }

  first(tag) {
    return this.ctx.getWebSockets(tag).find((ws) => ws.readyState === WebSocket.OPEN);
  }

  host(room) {
    // The same host, back after its connection broke.
    for (const old of this.ctx.getWebSockets(`host:${room}`)) end(old, 1000, "replaced");
    return this.accept("host", room, null, [`host:${room}`]).response;
  }

  guest(room) {
    const host = this.first(`host:${room}`);
    if (!host) return refuse(404, "this room isn't open");
    if (this.ctx.getWebSockets(`guests:${room}`).length >= MAX_GUESTS) return refuse(503, "too many guests");
    const id = crypto.randomUUID().replaceAll("-", "");
    this.waiting.set(id, []);
    const { response } = this.accept("guest", room, id, [`guests:${room}`, `guest:${id}`]);
    host.send(JSON.stringify({ guest: id }));
    return response;
  }

  hostEnd(room, id) {
    const guest = this.first(`guest:${id}`);
    if (guest?.deserializeAttachment().room !== room) return refuse(404, "this guest left");
    if (this.first(`end:${id}`)) return refuse(409, "already there");
    const { server, response } = this.accept("end", room, id, [`end:${id}`]);
    for (const message of this.waiting.get(id) ?? []) server.send(message);
    this.waiting.delete(id);
    return response;
  }

  webSocketMessage(ws, message) {
    const { kind, id } = ws.deserializeAttachment();
    if (kind === "host") return;
    if ((message.length ?? message.byteLength) > MAX_MESSAGE) return this.over(ws, 1009, "message too long");
    const now = Date.now();
    let said = this.said.get(ws);
    if (!said || now - said.since > 10_000) this.said.set(ws, (said = { since: now, count: 0 }));
    if (++said.count > MAX_IN_TEN_SECS) return this.over(ws, 1008, "too many messages");
    const other = this.first(`${kind === "guest" ? "end" : "guest"}:${id}`);
    if (other) return other.send(message);
    const waiting = this.waiting.get(id);
    if (kind === "end" || !waiting || waiting.length >= MAX_WAITING) return this.over(ws, 1008, "nobody there");
    waiting.push(message);
  }

  webSocketClose(ws) {
    this.over(ws, 1000, "closed");
  }

  webSocketError(ws) {
    this.over(ws, 1011, "broken");
  }

  /** Ends a connection, and the one it was joined to. */
  over(ws, code, why) {
    const { kind, id } = ws.deserializeAttachment();
    end(ws, code, why);
    if (kind === "host") return;
    this.waiting.delete(id);
    for (const tag of [`guest:${id}`, `end:${id}`]) {
      for (const other of this.ctx.getWebSockets(tag)) if (other !== ws) end(other, code, why);
    }
  }
}

function end(ws, code, why) {
  try {
    ws.close(code, why);
  } catch {
    // Already closed.
  }
}
