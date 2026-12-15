import type {
  Address,
  AddressBook,
  AttachmentInfo,
  Contact,
  ContactAddress,
  ContactRow,
  StoredContact,
  ContactDraft,
  Draft,
  Flags,
  MailboxRef,
  OutgoingAttachment,
  MailboxUids,
  MessageRef,
  SetupMessage,
  SearchQuery,
  DraftRef,
  AccountConfig as NativeAccountConfig,
  AuthMethod as NativeAuthMethod,
  Credentials as NativeCredentials,
  OAuthProvider as NativeOAuthProvider,
  DiscoveredSettings as NativeDiscoveredSettings,
  Mailbox as NativeMailbox,
  Category as NativeCategory,
  ListFilter as NativeListFilter,
  MailboxRole as NativeMailboxRole,
  MailItem as NativeMailItem,
  StoredMessage as NativeStoredMessage,
  MessageBody as NativeMessageBody,
  MessageSummary as NativeMessageSummary,
  Encryption as NativeEncryption,
  EncryptionPlan as NativeEncryptionPlan,
  Keyring,
  PreferEncrypt as NativePreferEncrypt,
  Recommendation as NativeRecommendation,
  Key as NativeKey,
  SignatureCheck as NativeSignatureCheck,
  SignatureStatus as NativeSignatureStatus,
  Security as NativeSecurity,
  ServerConfig as NativeServerConfig,
  TlsFailure as NativeTlsFailure,
  Claim as NativeClaim,
} from '@mailbowox/core-native';

// The bindings' types, except where the app keeps strings for enums and numbers for dates because it stores them.
// src/core/index.ts converts those fields.
export type {
  Address,
  AttachmentInfo,
  Contact,
  ContactDraft,
  ContactAddress,
  ContactRow,
  ContactValue,
  Draft,
  DraftRef,
  Flags,
  Keyring,
  OutgoingAttachment,
  SearchQuery,
  SetupMessage,
  StoredContact,
} from '@mailbowox/core-native';

type EnumName<E> = Uncapitalize<Extract<keyof E, string>>;

export type Security = EnumName<typeof NativeSecurity>;
export type MailboxRole = EnumName<typeof NativeMailboxRole>;
export type Category = EnumName<typeof NativeCategory>;
export type TlsFailure = EnumName<typeof NativeTlsFailure>;
export type AuthMethod = EnumName<typeof NativeAuthMethod>;
type Encryption = EnumName<typeof NativeEncryption>;
type SignatureStatus = EnumName<typeof NativeSignatureStatus>;
export type OAuthProvider = EnumName<typeof NativeOAuthProvider>;
export type PreferEncrypt = EnumName<typeof NativePreferEncrypt>;
type Recommendation = EnumName<typeof NativeRecommendation>;
export type Claim = EnumName<typeof NativeClaim>;
export type DiscoverySource = 'autoconfig' | 'ispdb' | 'provider' | 'srv' | 'mx' | 'probe';

export type ServerConfig = Omit<NativeServerConfig, 'security'> & { security: Security };
type Credentials = Omit<NativeCredentials, 'method'> & { method: AuthMethod };
export type AccountConfig = Omit<NativeAccountConfig, 'imap' | 'smtp' | 'credentials'> & {
  imap: ServerConfig;
  smtp: ServerConfig;
  credentials: Credentials;
};
export type Mailbox = Omit<NativeMailbox, 'role'> & { role?: MailboxRole };
// What a summary says of its sender's Autocrypt key stays in the core, which learns from it when it syncs.
export type MessageSummary = Omit<NativeMessageSummary, 'date' | 'category' | 'autocrypt' | 'sendAt'> & {
  date: number;
  category: Category;
  sendAt?: number;
};
export type ListFilter = Omit<NativeListFilter, 'category' | 'since'> & { category?: Category; since?: number };
type SignatureCheck = Omit<NativeSignatureCheck, 'status'> & { status: SignatureStatus };
// The keys a body's Autocrypt-Gossip gives stay in the core, which learns them when it fetches the body.
export type MessageBody = Omit<NativeMessageBody, 'encryption' | 'signature' | 'gossip'> & {
  encryption: Encryption;
  signature?: SignatureCheck;
};
export type Key = Omit<NativeKey, 'createdAt'> & { createdAt: number };
export type EncryptionPlan = Omit<NativeEncryptionPlan, 'recommendation'> & { recommendation: Recommendation };
export type MailItem = Omit<NativeMailItem, 'summary'> & { summary: MessageSummary };
type StoredMessage = Omit<NativeStoredMessage, 'summary'> & { summary: MessageSummary };
// `latest` is the newest message in the viewed mailbox, `inView` all of them there, `messages` the whole
// conversation across the account's mailboxes; oldest first.
export type Conversation = { latest: StoredMessage; messages: StoredMessage[]; inView: StoredMessage[] };
export type Cursor = { date: number; account: string; uid: number };
type Oldest = { uid: number; date: number; uidValidity: number };
// `claim` is the draft to send later this device claimed, still in its mailbox.
export type QueuedMessage = {
  id: number;
  account: string;
  queuedAt: number;
  error: string | null;
  draft: Draft;
  claim?: DraftRef;
};
type ScheduledDraft = { draft: DraftRef; sendAt: number };
// A composer's local draft attachment; `data` is missing while a forwarded one is still downloading.
export type DraftAttachment = { key: string; filename: string; mimeType: string; size: number; data?: ArrayBuffer };
type SyncOutcome = { reset: boolean; truncated: boolean; arrived: MessageSummary[]; uidValidity: number };
export type DiscoveredSettings = Omit<NativeDiscoveredSettings, 'imap' | 'smtp' | 'source'> & {
  imap?: ServerConfig;
  smtp?: ServerConfig;
  source: DiscoverySource;
};

export interface MailSession {
  listMailboxes(): Promise<Mailbox[]>;
  createMailbox(name: string): Promise<void>;
  renameMailbox(from: string, to: string): Promise<void>;
  deleteMailbox(name: string): Promise<void>;
  fetchOlder(mailbox: string, uidValidity: number, beforeUid: number, limit: number): Promise<MessageSummary[]>;
  fetchBody(mailbox: string, uidValidity: number, uid: number, allowRemote: boolean, keyring: Keyring): Promise<MessageBody>;
  fetchAttachment(
    mailbox: string,
    uidValidity: number,
    uid: number,
    attachment: AttachmentInfo,
    secretKeys: string[],
  ): Promise<ArrayBuffer>;
  setFlags(mailbox: string, uidValidity: number, uids: number[], add: Partial<Flags>, remove: Partial<Flags>): Promise<void>;
  moveMessages(mailbox: string, uidValidity: number, uids: number[], destination: string): Promise<MailboxUids | undefined>;
  deleteMessages(mailbox: string, uidValidity: number, uids: number[]): Promise<void>;
  search(mailbox: string, query: string): Promise<MailboxUids>;
  fetchSummaries(mailbox: string, uidValidity: number, uids: number[]): Promise<MessageSummary[]>;
  append(mailbox: string, raw: ArrayBuffer, flags: Partial<Flags>): Promise<number | undefined>;
  waitForChanges(mailbox: string, timeoutSecs: number): Promise<boolean>;
  findSetupMessage(address: string): Promise<SetupMessage | undefined>;
  canSchedule(mailbox: string): Promise<boolean>;
  claimDraft(draft: DraftRef, keyword: string, takeOver: boolean): Promise<Claim>;
  takeDraft(draft: DraftRef, keyword: string): Promise<Claim>;
  releaseDraft(draft: DraftRef, keyword: string): Promise<void>;
  openDraft(draft: DraftRef, keyring: Keyring): Promise<Draft>;
  logout(): Promise<void>;
}

export interface MailStore {
  syncMailbox(session: MailSession, account: string, mailbox: string, limit: number): Promise<SyncOutcome>;
  saveMailboxes(account: string, mailboxes: Mailbox[]): Promise<void>;
  mailboxes(account: string): Promise<Mailbox[]>;
  renameMailbox(account: string, from: string, to: string, delimiter: string | undefined): Promise<void>;
  forgetMailbox(account: string, name: string): Promise<void>;
  unreadCounts(account: string): Promise<Map<string, number>>;
  count(boxes: MailboxRef[], filter: ListFilter): Promise<number>;
  page(boxes: MailboxRef[], before: Cursor | undefined, limit: number, grouped: boolean, filter: ListFilter): Promise<Conversation[]>;
  loadPage(
    boxes: MailboxRef[],
    before: Cursor | undefined,
    limit: number,
    grouped: boolean,
    filter: ListFilter,
    fetchOlder: (before: MessageRef, limit: number) => Promise<MessageSummary[]>,
  ): Promise<Conversation[]>;
  conversation(message: MessageRef, grouped: boolean): Promise<Conversation | undefined>;
  message(message: MessageRef): Promise<StoredMessage | undefined>;
  messages(refs: MessageRef[]): Promise<StoredMessage[]>;
  threadItems(account: string, mailbox: string, uidValidity: number, thread: string): Promise<StoredMessage[]>;
  putMessages(items: MailItem[]): Promise<void>;
  addOlder(account: string, mailbox: string, uidValidity: number, summaries: MessageSummary[]): Promise<void>;
  removeMessages(refs: MessageRef[]): Promise<void>;
  oldest(account: string, mailbox: string): Promise<Oldest | undefined>;
  cachedBody(message: MessageRef, allowRemote: boolean): Promise<MessageBody | undefined>;
  fetchBody(session: MailSession, message: MessageRef, allowRemote: boolean, secretKeys: string[]): Promise<MessageBody>;
  savePublicKeys(keys: Key[]): Promise<void>;
  publicKeys(): Promise<Key[]>;
  encryptionPlan(secret: string[], own: string[], addresses: string[], mutual: boolean, reply: boolean): Promise<EncryptionPlan>;
  deletePublicKey(fingerprint: string): Promise<void>;
  forgetSecuredBodies(): Promise<void>;
  blockedCount(message: MessageRef): Promise<number | undefined>;
  seenAddresses(): Promise<Address[]>;
  search(boxes: MailboxRef[], query: SearchQuery, limit: number): Promise<StoredMessage[]>;
  storedAccounts(): Promise<string[]>;
  deleteAccount(account: string): Promise<void>;
  syncContacts(config: AccountConfig, account: string, home: string): Promise<void>;
  addressBooks(): Promise<(AddressBook & { account: string })[]>;
  putContact(account: string, book: string, contact: Contact): Promise<void>;
  removeContact(account: string, href: string): Promise<void>;
  contacts(words: string[]): Promise<ContactRow[]>;
  contactAddresses(): Promise<ContactAddress[]>;
  contact(account: string, href: string): Promise<StoredContact | undefined>;
  enqueue(account: string, draft: Draft, error: string | null, claim?: DraftRef): Promise<number>;
  queuedMessages(): Promise<QueuedMessage[]>;
  queuedMessage(id: number): Promise<QueuedMessage | undefined>;
  queuedAttachments(id: number): Promise<OutgoingAttachment[]>;
  removeQueued(id: number): Promise<void>;
  setQueuedError(id: number, error: string | null): Promise<void>;
  dropQueuedClaim(id: number): Promise<void>;
  scheduledDrafts(account: string, mailbox: string): Promise<ScheduledDraft[]>;
  setDraftAttachments(slot: string, attachments: DraftAttachment[]): Promise<void>;
  setOwnAddresses(account: string, emails: string[]): Promise<void>;
  avatar(email: string): Promise<{ source?: string; checkedAt: number } | undefined>;
  setAvatar(email: string, source: string | undefined): Promise<void>;
  moveSender(account: string, email: string, category: Category): Promise<void>;
  draftAttachments(slot: string): Promise<DraftAttachment[]>;
}

export interface Core {
  discover(email: string): Promise<DiscoveredSettings | undefined>;
  verifyIncoming(config: AccountConfig): Promise<void>;
  verifyOutgoing(config: AccountConfig): Promise<void>;
  connect(config: AccountConfig): Promise<MailSession>;
  // `autocrypt` announces the sender's OpenPGP key with this preference.
  sendMessage(config: AccountConfig, draft: Draft, keyring: Keyring, autocrypt?: PreferEncrypt): Promise<ArrayBuffer>;
  // `sendAt` (Unix seconds) marks a draft any device sends once it is due.
  buildMessage(draft: Draft, keyring: Keyring, sendAt?: number): Promise<ArrayBuffer>;
  // Returns the Setup Code, which is shown once and never kept.
  sendSetupMessage(config: AccountConfig, keyring: Keyring, prefer: PreferEncrypt): Promise<string>;
  importSetupMessage(raw: ArrayBuffer, address: string, code: string): { keys: Key[]; prefer: PreferEncrypt };
  configureRelay(url: string, token: string): void;
  htmlToText(html: string): string;
  mailboxDisplayName(name: string): string;
  mailboxImapName(name: string): string;
  oauthProvider(imapHost: string): OAuthProvider | undefined;
  passwordKey(password: string, salt: Uint8Array): Promise<Uint8Array>;
  discoverContacts(config: AccountConfig): Promise<string | undefined>;
  createContact(config: AccountConfig, addressBook: string, draft: ContactDraft): Promise<Contact>;
  updateContact(config: AccountConfig, contact: Contact, draft: ContactDraft): Promise<Contact>;
  deleteContact(config: AccountConfig, href: string, etag: string | undefined): Promise<void>;
  unsubscribeOneClick(url: string): Promise<void>;
  pgpGenerateKey(name: string, email: string): Key;
  pgpAddPostQuantumSubkey(armored: string): Key;
  importSecretKeys(data: ArrayBuffer, passphrase: string): Key[];
  readPublicKeys(data: ArrayBuffer): Key[];
  openStore(path: string): Promise<MailStore>;
  openStoreWith(run: (request: ArrayBuffer) => Promise<ArrayBuffer>, database: string): Promise<MailStore>;
}
