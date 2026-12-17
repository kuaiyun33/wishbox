export interface NearbyProfile {
  serverId: string;
  serverName: string;
  deviceId: string;
  host: string;
  port: number;
  pin: string;
}

export interface NearbyMember {
  id: string;
  name: string;
  isHost: boolean;
  isOnline: boolean;
  isSelf: boolean;
  lastSeen: string | null;
  platform: string;
}

export type NearbyMessageStatus =
  | "delivered" | "offered" | "accepted" | "paused" | "complete" | "cancelled" | "rejected" | "failed";

export interface NearbyMessage {
  id: string;
  sequence: number;
  senderId: string;
  senderName: string;
  kind: "text" | "file";
  text: string | null;
  name: string | null;
  size: number;
  createdAt: string;
  status: NearbyMessageStatus;
  offset: number;
  replyToId: string | null;
  replySender: string | null;
  replyPreview: string | null;
}

export interface NearbyPage {
  messages: NearbyMessage[];
  hasMore: boolean;
}

export interface NearbySync extends NearbyPage {
  cursor: number;
  presenceVersion: number;
  members: NearbyMember[];
  server: { id: string; name: string };
  selfId: string;
}

export type NearbyEvent =
  | { kind: "upsert"; payload: NearbyMessage }
  | { kind: "delete"; messageId: string }
  | { kind: "clear"; payload: { throughSeq: number } };

export interface NearbyEvents {
  cursor: number;
  presenceVersion: number;
  members: NearbyMember[];
  events: NearbyEvent[];
}

export type NearbyTransferStatus = "running" | "waiting" | "paused" | "complete" | "cancelled" | "failed";

export interface NearbyTransfer {
  id: string;
  name: string;
  size: number;
  offset: number;
  upload: boolean;
  status: NearbyTransferStatus;
  error: string | null;
}

/** 群聊网页预览的后端原始字段 */
export interface NearbyLinkPreview {
  title: string;
  description: string;
  /** 已验证的封面图片数据地址 */
  image: string | null;
}

export interface NearbyThumbnail {
  kind: "image" | "video" | "pdf" | "audio" | "document";
  data: string;
  width: number;
  height: number;
}

export interface NearbySettings {
  profile: NearbyProfile | null;
  receiveFolder: string;
}

export interface NearbyConnection {
  profile: NearbyProfile | null;
  snapshot: NearbySync | null;
  pending: boolean;
}
export interface NearbyComputer {
  id: string;
  name: string;
  host: string;
  port: number;
}
