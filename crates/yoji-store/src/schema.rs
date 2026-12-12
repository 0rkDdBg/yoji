//! Schema migrations, applied in order and tracked in `PRAGMA user_version`.

pub(crate) const MIGRATIONS: &[&str] = &[
    // 1: accounts, mailboxes, messages and their locations, and the operation
    // queue.
    r#"
CREATE TABLE account (
    id            INTEGER PRIMARY KEY,
    email         TEXT NOT NULL,
    display_name  TEXT NOT NULL,
    imap_host     TEXT NOT NULL,
    imap_port     INTEGER NOT NULL,
    smtp_host     TEXT,
    smtp_port     INTEGER,
    username      TEXT NOT NULL,
    settings_json TEXT NOT NULL DEFAULT '{}',
    created_at    INTEGER NOT NULL
);

CREATE TABLE mailbox (
    id              INTEGER PRIMARY KEY,
    account_id      INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    -- The name exactly as the server sends it (modified UTF-7 on most).
    path_wire       TEXT NOT NULL,
    name            TEXT NOT NULL,
    delimiter       TEXT,
    role            TEXT,
    attrs           TEXT NOT NULL DEFAULT '',
    selectable      INTEGER NOT NULL DEFAULT 1,
    -- No longer in LIST. Kept so that a folder that comes back gets the
    -- same id, but its locations are dropped.
    gone            INTEGER NOT NULL DEFAULT 0,
    -- Written only from SELECT/EXAMINE; NULL means the server did not say.
    uidvalidity     INTEGER,
    uidnext         INTEGER,
    highestmodseq   INTEGER,
    exists_count    INTEGER,
    -- Written only from STATUS.
    server_unseen   INTEGER,
    -- Every UID in [lowest_uid, highest_uid] has been ingested.
    lowest_uid      INTEGER,
    highest_uid     INTEGER,
    backfill_done   INTEGER NOT NULL DEFAULT 0,
    last_new_check  INTEGER,
    last_flag_sweep INTEGER,
    last_full_sweep INTEGER,
    UNIQUE (account_id, path_wire)
);

CREATE TABLE message (
    id               INTEGER PRIMARY KEY,
    account_id       INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    -- Hash of the raw Message-ID, Date, From and Subject bytes.
    key              BLOB NOT NULL,
    msgid            TEXT,
    thread_id        INTEGER NOT NULL DEFAULT 0,
    date             INTEGER,
    internal_date    INTEGER,
    from_name        TEXT,
    from_addr        TEXT,
    to_json          TEXT NOT NULL DEFAULT '[]',
    cc_json          TEXT NOT NULL DEFAULT '[]',
    subject          TEXT,
    snippet          TEXT,
    has_attachments  INTEGER NOT NULL DEFAULT 0,
    size             INTEGER,
    raw_headers      BLOB,
    -- 0 headers only, 1 raw message on disk, 2 fetching failed.
    body_state       INTEGER NOT NULL DEFAULT 0,
    fetch_attempts   INTEGER NOT NULL DEFAULT 0,
    fail_reason      TEXT,
    charset_override TEXT,
    -- Set when the last location went away; collected later.
    orphan_since     INTEGER,
    UNIQUE (account_id, key)
);
CREATE INDEX message_msgid ON message (account_id, msgid);
CREATE INDEX message_thread ON message (thread_id);
CREATE INDEX message_orphan ON message (orphan_since) WHERE orphan_since IS NOT NULL;

-- In-Reply-To and References, for threading.
CREATE TABLE msgref (
    message_id INTEGER NOT NULL REFERENCES message(id) ON DELETE CASCADE,
    ref        TEXT NOT NULL,
    PRIMARY KEY (message_id, ref)
) WITHOUT ROWID;
CREATE INDEX msgref_ref ON msgref (ref);

CREATE TABLE location (
    id           INTEGER PRIMARY KEY,
    message_id   INTEGER NOT NULL REFERENCES message(id) ON DELETE CASCADE,
    mailbox_id   INTEGER NOT NULL REFERENCES mailbox(id) ON DELETE CASCADE,
    uidvalidity  INTEGER NOT NULL,
    -- NULL for the placeholder a pending move puts in its destination.
    uid          INTEGER,
    server_flags INTEGER NOT NULL DEFAULT 0,
    keywords     TEXT NOT NULL DEFAULT '',
    -- server_flags with the queued operations applied; what the UI shows.
    flags        INTEGER NOT NULL DEFAULT 0,
    -- A queued move or delete takes the location out of view.
    hidden       INTEGER NOT NULL DEFAULT 0,
    -- Moved or deleted on the server by us. Sync must not bring it back
    -- until a full sweep that started later still sees the UID.
    tombstone_at INTEGER,
    date         INTEGER,
    UNIQUE (mailbox_id, uidvalidity, uid)
);
CREATE INDEX location_message ON location (message_id);
CREATE INDEX location_list ON location (mailbox_id, date DESC);

-- One user action (a key press) can queue several operations, one per
-- mailbox; undo works on actions.
CREATE TABLE action (
    id         INTEGER PRIMARY KEY,
    label      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    undone     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE pending_op (
    id          INTEGER PRIMARY KEY,
    action_id   INTEGER REFERENCES action(id) ON DELETE SET NULL,
    account_id  INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    mailbox_id  INTEGER NOT NULL REFERENCES mailbox(id) ON DELETE CASCADE,
    uidvalidity INTEGER NOT NULL,
    kind        TEXT NOT NULL,
    payload     TEXT NOT NULL,
    -- How far a multi-step operation got (a move's COPY, say), so that a
    -- retry after a crash does not repeat a step that is not idempotent.
    progress    TEXT,
    -- pending, running, done, failed, cancelled
    state       TEXT NOT NULL DEFAULT 'pending',
    attempts    INTEGER NOT NULL DEFAULT 0,
    next_at     INTEGER NOT NULL DEFAULT 0,
    last_error  TEXT,
    created_at  INTEGER NOT NULL,
    finished_at INTEGER
);
CREATE INDEX pending_op_due ON pending_op (account_id, state, next_at);

CREATE TABLE op_target (
    op_id       INTEGER NOT NULL REFERENCES pending_op(id) ON DELETE CASCADE,
    location_id INTEGER NOT NULL REFERENCES location(id) ON DELETE CASCADE,
    -- 'src' for the location acted on, 'dest' for a move's placeholder.
    role        TEXT NOT NULL,
    -- The location's flags as shown just before the action, for undo.
    prev_flags  INTEGER NOT NULL,
    PRIMARY KEY (op_id, location_id)
) WITHOUT ROWID;
CREATE INDEX op_target_location ON op_target (location_id);
"#,
    // 2: full-text search. The index is contentless so that bodies are not
    // stored twice, and its rowid is the message id. Every message starts out
    // due for indexing and is due again when its body arrives.
    r#"
CREATE VIRTUAL TABLE search USING fts5(
    sender, recipients, subject, body,
    content = '', contentless_delete = 1, tokenize = 'unicode61 remove_diacritics 2'
);
ALTER TABLE message ADD COLUMN index_due INTEGER NOT NULL DEFAULT 1;
CREATE INDEX message_index_due ON message (id) WHERE index_due = 1;
CREATE INDEX message_date ON message (date);
"#,
    // 3: composing mail. A draft is what the composer edits. Its copies in
    // the drafts folder, and the copy of the sent message in the sent folder,
    // are ordinary messages that an append operation puts there.
    r#"
CREATE TABLE draft (
    id            INTEGER PRIMARY KEY,
    account_id    INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    -- Fixed when the draft is made: its server copies and the message
    -- finally sent all carry it.
    msgid         TEXT NOT NULL,
    -- new, reply, reply_all, forward
    kind          TEXT NOT NULL DEFAULT 'new',
    source_id     INTEGER REFERENCES message(id) ON DELETE SET NULL,
    in_reply_to   TEXT,
    refs_json     TEXT NOT NULL DEFAULT '[]',
    to_json       TEXT NOT NULL DEFAULT '[]',
    cc_json       TEXT NOT NULL DEFAULT '[]',
    bcc_json      TEXT NOT NULL DEFAULT '[]',
    subject       TEXT NOT NULL DEFAULT '',
    -- What the user wrote: the editor's HTML, or text when plain.
    body          TEXT NOT NULL DEFAULT '',
    plain         INTEGER NOT NULL DEFAULT 0,
    -- The original a reply quotes or a forward passes on, as it was when
    -- the draft was made.
    quote_html    TEXT,
    quote_text    TEXT,
    include_quote INTEGER NOT NULL DEFAULT 1,
    -- editing, sending, failed
    state         TEXT NOT NULL DEFAULT 'editing',
    error         TEXT,
    -- The failed send may have gone out all the same.
    unsure        INTEGER NOT NULL DEFAULT 0,
    -- Bumped by every change; the server copy was made from server_rev.
    rev           INTEGER NOT NULL DEFAULT 1,
    server_rev    INTEGER NOT NULL DEFAULT 0,
    server_copy   INTEGER REFERENCES message(id) ON DELETE SET NULL,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);
CREATE INDEX draft_msgid ON draft (account_id, msgid);

CREATE TABLE draft_attachment (
    id           INTEGER PRIMARY KEY,
    draft_id     INTEGER NOT NULL REFERENCES draft(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    content_type TEXT NOT NULL,
    size         INTEGER NOT NULL,
    data         BLOB NOT NULL
);
CREATE INDEX draft_attachment_draft ON draft_attachment (draft_id);
"#,
    // 4: multiple accounts. Each server is reached either with TLS from the
    // start or with STARTTLS (Proton Bridge, SMTP on 587).
    r#"
ALTER TABLE account ADD COLUMN imap_security TEXT NOT NULL DEFAULT 'tls';
ALTER TABLE account ADD COLUMN smtp_security TEXT NOT NULL DEFAULT 'tls';
UPDATE account SET smtp_security = 'starttls' WHERE smtp_port IS NOT NULL AND smtp_port != 465;
"#,
    // 5: more composing features. A draft can wait to be sent, either for the
    // seconds in which sending can be undone (state 'waiting') or until a
    // time the user picked ('scheduled'). send_tz is the user's time zone
    // offset at that time, for the Date header. A draft can also request a
    // read receipt, be marked important, and be sent from another address of
    // the account.
    r#"
ALTER TABLE draft ADD COLUMN send_at INTEGER;
ALTER TABLE draft ADD COLUMN send_tz INTEGER NOT NULL DEFAULT 0;
ALTER TABLE draft ADD COLUMN receipt INTEGER NOT NULL DEFAULT 0;
ALTER TABLE draft ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;
ALTER TABLE draft ADD COLUMN from_name TEXT;
ALTER TABLE draft ADD COLUMN from_addr TEXT;
CREATE INDEX draft_send_at ON draft (send_at) WHERE send_at IS NOT NULL;
"#,
    // 6: when a message was first seen in an inbox. A message found in junk
    // later, without yoji having moved it there, is one the server changed
    // its mind about. Mail already in an inbox counts from the migration on,
    // because where mail was before is not known.
    r#"
ALTER TABLE message ADD COLUMN inbox_at INTEGER;
UPDATE message SET inbox_at = CAST(strftime('%s', 'now') AS INTEGER)
WHERE id IN (SELECT l.message_id FROM location l JOIN mailbox b ON b.id = l.mailbox_id WHERE b.role = 'inbox');
"#,
    // 7: answers to meeting invitations, keyed by event UID, so the card in
    // the reader can show what the user answered.
    r#"
CREATE TABLE invite_answer (
    account_id INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
    uid        TEXT NOT NULL,
    partstat   TEXT NOT NULL,
    sequence   INTEGER NOT NULL DEFAULT 0,
    at         INTEGER NOT NULL,
    PRIMARY KEY (account_id, uid)
);
"#,
    // 8: how an account logs in: a password, or OAuth with Google or
    // Microsoft.
    r#"
ALTER TABLE account ADD COLUMN auth TEXT NOT NULL DEFAULT 'password';
"#,
    // 9: the address book. Addresses, phone numbers and groups are JSON lists
    // of strings. `source`, `href`, `etag` and `vcard` are for a CardDAV
    // address book: where the card came from, and the card as it was.
    r#"
CREATE TABLE contact (
    id         INTEGER PRIMARY KEY,
    uid        TEXT NOT NULL UNIQUE,
    name       TEXT NOT NULL DEFAULT '',
    emails     TEXT NOT NULL DEFAULT '[]',
    phones     TEXT NOT NULL DEFAULT '[]',
    org        TEXT NOT NULL DEFAULT '',
    note       TEXT NOT NULL DEFAULT '',
    categories TEXT NOT NULL DEFAULT '[]',
    source     TEXT NOT NULL DEFAULT 'local',
    href       TEXT,
    etag       TEXT,
    vcard      TEXT,
    updated_at INTEGER NOT NULL
);
"#,
    // 10: read receipts the user sent or refused, keyed by the Message-ID of
    // the message that requested them.
    r#"
CREATE TABLE receipt (
    msgid TEXT PRIMARY KEY,
    sent  INTEGER NOT NULL,
    at    INTEGER NOT NULL
);
"#,
    // 11: senders whose remote images load automatically: an address, or `@`
    // and a domain for everyone there.
    r#"
CREATE TABLE image_sender (
    pattern TEXT PRIMARY KEY,
    added   INTEGER NOT NULL
);
"#,
    // 12: signed and encrypted mail. OpenPGP keys and other people's S/MIME
    // certificates, keyed by fingerprint. addrs is lowercase and separated by
    // single spaces. A draft is signed and/or encrypted with OpenPGP or
    // S/MIME (crypto: 'pgp', 'smime').
    r#"
CREATE TABLE crypto_key (
    fingerprint TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    addrs       TEXT NOT NULL,
    label       TEXT NOT NULL,
    public      BLOB NOT NULL,
    secret      BLOB,
    created     INTEGER,
    expires     INTEGER,
    source      TEXT NOT NULL,
    added       INTEGER NOT NULL
);
ALTER TABLE draft ADD COLUMN crypto TEXT;
ALTER TABLE draft ADD COLUMN sign INTEGER NOT NULL DEFAULT 0;
ALTER TABLE draft ADD COLUMN encrypt INTEGER NOT NULL DEFAULT 0;
"#,
    // 13: address books and calendars on CardDAV and CalDAV servers. A
    // server is reached with an account's login or its own (own_secret). Its
    // books are the address books or calendars found there, and `main` is the
    // one new contacts (or added events) go to. A contact in a book has the
    // card's href, ETag and text on the server. `dirty` counts its local
    // changes not sent yet. Other tables:
    // - dav_gone: cards deleted locally, to be deleted on the server.
    // - dav_group: the group cards some servers keep (iCloud).
    // - dav_event: events yoji put in a calendar.
    // contact.uid is no longer unique: the same card may be in two books, or
    // in a book and also local only.
    r#"
CREATE TABLE dav_server (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL,
    account    INTEGER REFERENCES account(id) ON DELETE CASCADE,
    own_secret INTEGER NOT NULL DEFAULT 0,
    url        TEXT NOT NULL,
    username   TEXT NOT NULL,
    synced_at  INTEGER,
    error      TEXT
);
CREATE TABLE dav_book (
    id         INTEGER PRIMARY KEY,
    server     INTEGER NOT NULL REFERENCES dav_server(id) ON DELETE CASCADE,
    url        TEXT NOT NULL,
    name       TEXT NOT NULL DEFAULT '',
    color      TEXT,
    sync_token TEXT,
    main       INTEGER NOT NULL DEFAULT 0,
    UNIQUE (server, url)
);
CREATE TABLE contact_new (
    id         INTEGER PRIMARY KEY,
    uid        TEXT NOT NULL,
    name       TEXT NOT NULL DEFAULT '',
    emails     TEXT NOT NULL DEFAULT '[]',
    phones     TEXT NOT NULL DEFAULT '[]',
    org        TEXT NOT NULL DEFAULT '',
    note       TEXT NOT NULL DEFAULT '',
    categories TEXT NOT NULL DEFAULT '[]',
    book       INTEGER REFERENCES dav_book(id) ON DELETE CASCADE,
    href       TEXT,
    etag       TEXT,
    vcard      TEXT,
    dirty      INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    UNIQUE (book, href)
);
INSERT INTO contact_new (id, uid, name, emails, phones, org, note, categories, vcard, updated_at)
    SELECT id, uid, name, emails, phones, org, note, categories, vcard, updated_at FROM contact;
DROP TABLE contact;
ALTER TABLE contact_new RENAME TO contact;
CREATE INDEX contact_uid ON contact (uid);
CREATE INDEX contact_book ON contact (book);
CREATE TABLE dav_gone (
    book INTEGER NOT NULL REFERENCES dav_book(id) ON DELETE CASCADE,
    href TEXT NOT NULL,
    etag TEXT,
    PRIMARY KEY (book, href)
);
CREATE TABLE dav_group (
    book    INTEGER NOT NULL REFERENCES dav_book(id) ON DELETE CASCADE,
    href    TEXT NOT NULL,
    etag    TEXT,
    name    TEXT NOT NULL,
    members TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (book, href)
);
CREATE TABLE dav_event (
    book INTEGER NOT NULL REFERENCES dav_book(id) ON DELETE CASCADE,
    uid  TEXT NOT NULL,
    href TEXT NOT NULL,
    etag TEXT,
    PRIMARY KEY (book, uid)
);
"#,
    // 14: a send that the server deferred (a 4xx reply) or could not accept
    // is retried automatically (state 'retry', at send_at). retries counts
    // those attempts and is reset to 0 when the user sends.
    r#"
ALTER TABLE draft ADD COLUMN retries INTEGER NOT NULL DEFAULT 0;
"#,
];
