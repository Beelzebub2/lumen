/* Proves this page to the phone and the phone to this page, and encrypts what they say afterwards. The same handshake as
   the PC app's, in link/src/secure/handshake.rs, which explains it. Neither the PIN nor the saved key is ever sent. */
'use strict';

const LumenSecure = (() => {
  const { bytesToHex, chacha20poly1305, concatBytes, ed25519, hexToBytes, hkdf, hmac, randomBytes, sha256, utf8ToBytes, x25519 } = noble;

  const LABEL = 'lumen-lan-2';
  const text = utf8ToBytes;
  const mac = (key, ...parts) => hmac(sha256, key, concatBytes(...parts));

  /** Why the phone turned this page away: `code` is one of `codes` in link/src/secure.rs, or a word of this file. */
  class Refusal extends Error {
    constructor(code, retryAfter = 0) {
      super(`the phone refused: ${code}`);
      this.code = code;
      /** In seconds. */
      this.retryAfter = retryAfter;
    }
  }

  const bytes = (hex, length) => {
    const value = typeof hex === 'string' && hex.length === length * 2 ? hexToBytes(hex) : null;
    if (!value) throw new Refusal('protocol');
    return value;
  };

  // ---------------------------------------------------------------- the PIN (SPAKE2, as in the Rust crate spake2)

  const { Point } = ed25519;
  const M = Point.fromHex('15cfd18e385952982b6a8f8c7854963b58e34388c8e6dae891db756481a02312');
  const N = Point.fromHex('f04f2e7eb734b2a8f8b472eaf9c3c632576ac64aea650b496a8a20ff00e583c3');
  const PC_SIDE = 0x41;
  const PHONE_SIDE = 0x42;

  const scalar = (bigEndian) => BigInt(`0x${bytesToHex(bigEndian)}`) % Point.Fn.ORDER;

  /** What the PIN and the phone's half give: the secret, and this page's half for the phone. */
  function fromPin(pin, phoneHalf) {
    if (phoneHalf[0] !== PHONE_SIDE) throw new Refusal('protocol');
    const password = text(pin);
    const pinScalar = scalar(hkdf(sha256, password, undefined, text('SPAKE2 pw'), 48));
    const own = scalar(randomBytes(48));
    const half = Point.BASE.multiply(own).add(M.multiply(pinScalar)).toBytes();
    const theirs = phoneHalf.slice(1);
    const shared = Point.fromBytes(theirs).subtract(N.multiply(pinScalar)).multiply(own).toBytes();
    const secret = sha256(concatBytes(sha256(password), sha256(text('lumen pc')), sha256(text('lumen phone')), half, theirs, shared));
    return { secret, half: concatBytes(new Uint8Array([PC_SIDE]), half) };
  }

  // ---------------------------------------------------------------- the handshake

  /** Answers the phone's challenge with `proof`: `{key}`, the saved key's 64 hex digits, or `{pin}`. Returns what to
      send, and what the phone's proof and the keys have to be. */
  function answer(challenge, proof) {
    if (challenge.type === 'error') throw new Refusal(challenge.code, Math.ceil((challenge.retry_after || 0) / 1000));
    if (challenge.type !== 'challenge' || challenge.v !== 1 || !challenge.fresh) throw new Refusal('outdated');
    const nonce = bytes(challenge.nonce, 32);
    const phoneShare = bytes(challenge.fresh.share, 64);
    let secret;
    let by;
    if (proof.key) {
      secret = sha256(text(proof.key));
      by = { key: bytesToHex(mac(secret, text(LABEL), text(' who '), nonce)) };
    } else {
      const pin = fromPin(proof.pin, bytes(challenge.fresh.pin, 33));
      secret = pin.secret;
      by = { pin: bytesToHex(pin.half) };
    }
    const own = x25519.utils.randomSecretKey();
    const share = concatBytes(x25519.getPublicKey(own), randomBytes(32));
    const transcript = concatBytes(
      text(`${LABEL} screen ${proof.key ? 'key' : 'pin'} `), nonce, text(challenge.phone),
      phoneShare.slice(0, 32), share.slice(0, 32), phoneShare.slice(32), share.slice(32),
    );
    const known = hkdf(sha256, secret, undefined, text(LABEL), 32);
    const agreed = concatBytes(x25519.getSharedSecret(own, phoneShare.slice(0, 32)), known);
    const key = (direction) => hkdf(sha256, agreed, sha256(transcript), text(direction), 32);
    return {
      open: { type: 'open', v: 2, share: bytesToHex(share), by, proof: bytesToHex(mac(known, text('pc'), transcript)) },
      phoneProof: mac(known, text('phone'), transcript),
      send: key('pc>phone'),
      receive: key('phone>pc'),
    };
  }

  function check(reply, expected) {
    if (reply.type === 'error') throw new Refusal(reply.code, Math.ceil((reply.retry_after || 0) / 1000));
    const proof = reply.type === 'ok' ? bytes(reply.proof, 32) : new Uint8Array(32);
    // Compares all of it, so timing says nothing about how much matched.
    if (proof.reduce((different, byte, index) => different | (byte ^ expected[index]), 0) !== 0) throw new Refusal('impostor');
  }

  /** One direction's cipher. Each frame has a number, so one that is missing, repeated or changed doesn't open. */
  function direction(key) {
    let count = 0n;
    return () => {
      const nonce = new Uint8Array(12);
      new DataView(nonce.buffer).setBigUint64(4, count++);
      return chacha20poly1305(key, nonce);
    };
  }

  /** Talks to the phone over a new WebSocket to its `/signal`. Resolves once both have proven who they are, to a
      function that sends a message; then `onMessage` gets each message of the phone. Rejects with a `Refusal`, or an
      error when the socket closes first. Closes the socket when something on it doesn't open. */
  function connect(ws, proof, onMessage) {
    ws.binaryType = 'arraybuffer';
    return new Promise((resolve, reject) => {
      let keys = null;
      let next = null;
      const handle = (data) => {
        if (next) {
          onMessage(JSON.parse(new TextDecoder().decode(next().decrypt(new Uint8Array(data)))));
        } else if (!keys) {
          keys = answer(JSON.parse(data), proof);
          ws.send(JSON.stringify(keys.open));
        } else {
          check(JSON.parse(data), keys.phoneProof);
          next = direction(keys.receive);
          const seal = direction(keys.send);
          resolve((message) => ws.send(seal().encrypt(text(JSON.stringify(message)))));
        }
      };
      ws.addEventListener('message', (event) => {
        try {
          handle(event.data);
        } catch (error) {
          reject(error);
          ws.close();
        }
      });
      ws.addEventListener('close', () => reject(new Error('the phone closed the connection')));
    });
  }

  return { connect, Refusal };
})();
