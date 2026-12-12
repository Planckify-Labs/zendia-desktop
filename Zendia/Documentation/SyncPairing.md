# Pairing a phone by QR code (not built yet)

Firefox desktop lets a phone sign in by scanning a QR code ("Connect another device"). The desktop, already signed
in, is the **authority**; the phone is the **supplicant**. This page records what is known of the protocol, so it can
be built when it can be checked against Firefox on a real phone and a real account. Neither is available where Zendia
is built now, and a sign-in flow that can't be checked end to end should not ship. Zendia's own OAuth client (phase 2)
is not needed for this: the authority authorizes the phone with its own session.

## Confirmed from source (`mozilla/fxa-pairing-channel`, `src/*.js`, read 2026-12-12)

**Channel.** The authority opens `wss://<channel server>/v1/ws/` (Mozilla's is `channelserver.services.mozilla.com`);
the server's first message is JSON `{"channelid": "..."}`. The supplicant joins `/v1/ws/<channelid>`. The PSK is 32
random bytes (the channel key) given to the phone out of band; the PSK identity is the UTF-8 bytes of the channel id.
Outbound WebSocket frames are the bare base64url (with `=` padding) of one TLS record; inbound frames are JSON
`{"message": <base64url>, "sender": ...}`. One record per frame; no handshake message spans records.

**Roles.** The creator (authority) is the TLS **server**; the joiner (phone) is the TLS client.

**TLS 1.3, PSK only (`psk_ke`, no DHE), `TLS_AES_128_GCM_SHA256` (0x1301).**

- ClientHello: version `03 03`, 32-byte random, 32-byte session id, cipher suites `00 02 13 01`, compression `01 00`,
  extensions in order: supported_versions `00 2b 00 03 02 03 04`; psk_key_exchange_modes `00 2d 00 02 01 00`;
  pre_shared_key `00 29` (last): one identity (channel id bytes, obfuscated age 0) and one 32-byte binder.
- Binder: HMAC-SHA256 with `HKDF-Expand-Label(ext_binder_key, "finished", "", 32)` over SHA-256 of the ClientHello
  without its last 35 bytes.
- Key schedule: `ES = Extract(0^32, PSK)`; `ext_binder_key = Derive-Secret(ES, "ext binder", "")`;
  `HS = Extract(Derive-Secret(ES, "derived", ""), 0^32)`; `c/s hs traffic` over Hash(CH..SH);
  `MS = Extract(Derive-Secret(HS, "derived", ""), 0^32)`; `c/s ap traffic` over Hash(CH..server Finished). Each secret
  gives `key` (16) and `iv` (12) by HKDF-Expand-Label with the `tls13 ` prefix.
- ServerHello: version `03 03`, random, the client's session id echoed, `13 01`, compression `00`, extensions
  `00 0c`: supported_versions `00 2b 00 02 03 04` and pre_shared_key `00 29 00 02 00 00`. Then a ChangeCipherSpec
  record (`01`), then EncryptedExtensions (`08 00 00 02 00 00`) and Finished (`14 00 00 20` + verify data) under
  `s hs traffic`; the client answers with its Finished under `c hs traffic`; both switch to the application keys.
- Records: header `type | 03 03 | length`; encrypted records carry `content || inner type` (no padding) as type 23 with
  the 5-byte header as AAD; nonce = iv XOR big-endian sequence number; at most 2^14 bytes of plaintext.
- Application data: one JSON object per record.

## Not confirmed (summaries only; check against Firefox's source before building)

- The pairing URL in the QR code (likely `https://accounts.firefox.com/pair#channel_id=<id>&channel_key=<base64url
  key>`).
- The channel messages (`pair:supp:request`, `pair:auth:metadata` with `{email, avatar, displayName, deviceName}`,
  `pair:supp:authorize`, `pair:auth:authorize` with the OAuth `code` and `state`) and their envelope
  (`{"message", "data"}`).
- The WebChannel commands the pairing page sends (`fxaccounts:pair_supplicant_metadata`, `pair_heartbeat`,
  `pair_authorize`, `pair_decline`, `pair_complete`) and the page's URL (the OAuth URI with `client_id`, `scope`,
  `email`, `uid`, `channel_id` and `redirect_uri=urn:ietf:wg:oauth:2.0:oob:pair-auth-webchannel`).
- The authorization the authority makes for the phone: FxA's `POST /v1/oauth/authorization` with the session token,
  the phone's `client_id`, `state`, `scope`, `code_challenge`, `access_type=offline`, and `keys_jwe` (the scoped keys
  encrypted to the phone's `keys_jwk`, as `encrypt_jwe_ecdh_es_a256gcm` already does for sign-in).

## Where it would go

The SyncServer (`Services/SyncServer`), beside the WebChannel handling: a `pairing.rs` with the channel and the TLS
server above, a `CoreToSync::BeginPairing` that returns the URL for a QR code (the QR drawing exists for Web Share), and
the WebChannel commands. A loopback test can run both TLS sides; only a real phone proves the flow.
