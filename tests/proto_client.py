#!/usr/bin/env python3
"""Test client for protocol v1 (docs/protocol-v1.md). Standard library only.

  python proto_client.py --selftest
  python proto_client.py --ip 192.168.1.11 --code 123456 [--seconds 5] [--keep]

--selftest : checks the test vectors from the document.
--ip/--code: walks through the protocol against a real phone (info, wrong code, pair,
             signed audio, bad packets, unpair). --keep skips the final unpair.
"""
import argparse
import hashlib
import hmac
import json
import math
import os
import socket
import struct
import sys
import time

AUDIO_PORT = 5004
CTRL_PORT = 5006
RATE = 48000
FRAMES = 240          # 5 ms per packet -> 200 packets/s


# ----------------------------------------------------------------------------- crypto

def H(k, *parts):
    """HMAC-SHA256(k, a || 0x00 || b || ...) with the parts (bytes) separated by 0x00."""
    return hmac.new(k, b"\x00".join(parts), hashlib.sha256).digest()


def k0_of(code):
    return hashlib.sha256(("awc1|" + code).encode()).digest()


def pair_proof(k0, pc_id, n1):
    return H(k0, b"pair", pc_id.encode(), n1)


def session_key(k0, n1, n2):
    return H(k0, b"key", n1, n2)


def phone_proof(K, n1, n2):
    return H(K, b"phone", n1, n2)


def unpair_mac(K, pc_id):
    return H(K, b"unpair", pc_id.encode())


def alive_request_mac(K, pc_id, n, ip):
    return H(K, b"alive-req", pc_id.encode(), n, ip.encode())


def alive_mac(K, n, ip):
    return H(K, b"alive", n, ip.encode())


def build_packet(K, seq, ts_us, pcm, magic=0xA7, version=1):
    head = struct.pack("<BBHIQ", magic, version, 0, seq & 0xFFFFFFFF, ts_us)
    sig = hmac.new(K, head + pcm, hashlib.sha256).digest()[:8]
    return head + pcm + sig


# ----------------------------------------------------------------------------- selftest

def selftest():
    n1 = bytes.fromhex("000102030405060708090a0b0c0d0e0f")
    n2 = bytes.fromhex("101112131415161718191a1b1c1d1e1f")
    k0 = k0_of("123456")
    K = session_key(k0, n1, n2)
    pkt = build_packet(K, 42, 1234567890123, bytes.fromhex("0100ffff0200feff"))
    checks = [
        ("k0", k0.hex(), "52e9e67bd4115ea7b4030ef97195276603eeca136f839e507b76ed32a42d1283"),
        ("proof (pc)", pair_proof(k0, "pc-test", n1).hex(), "8ff7d83761d3933a1c36a91307627e4b7a249c5b8853710265a1b9f001858902"),
        ("K", K.hex(), "a95d7a534df93be1b13b411bdd3d88735ffa9a510bab22918302cac6f02bbc73"),
        ("proof (cel)", phone_proof(K, n1, n2).hex(), "87453cb5d6b4c449aba5544cc7568f0adb4faa9f930ab9b92bd902f3af21032f"),
        ("unpair mac", unpair_mac(K, "pc-test").hex(), "18cc45c584bff3ae4a1e965a0d20c72b1f40980c1b89057de33c782feaf84c3c"),
        ("alive req", alive_request_mac(K, "pc-test", bytes(range(0x20, 0x30)), "192.0.2.10").hex(), "1957c6ed5d263fff35bc2448445e4c06fc33c326ff2a8f29d4b56981aea11869"),
        ("alive resp", alive_mac(K, bytes(range(0x20, 0x30)), "192.0.2.10").hex(), "4bb54dc04e7d4368249ba0318ad2a0988035c1b77c8f4da7a08f9524369f3b3b"),
        ("header", pkt[:16].hex(), "a70100002a000000cb04fb711f010000"),
        ("PCM", pkt[16:24].hex(), "0100ffff0200feff"),
        ("signature", pkt[24:].hex(), "ce6cadebe0561871"),
    ]
    ok = True
    for name, got, want in checks:
        good = got == want
        ok &= good
        print(f"  [{'OK' if good else 'FAIL'}] {name}" + ("" if good else f"\n      got      {got}\n      expected {want}"))
    print("SELFTEST:", "OK" if ok else "FAIL")
    return ok


# ----------------------------------------------------------------------------- against the phone

class Result:
    def __init__(self):
        self.rows = []

    def check(self, name, cond, detail=""):
        self.rows.append((name, bool(cond), detail))
        print(f"  [{'OK' if cond else 'FAIL'}] {name}" + (f" -- {detail}" if detail else ""))
        return bool(cond)


def ask(sock, ip, msg, timeout=2.0):
    """Sends a control JSON and returns the answer (dict) or None if there was none."""
    sock.sendto(json.dumps(msg).encode(), (ip, CTRL_PORT))
    sock.settimeout(timeout)
    try:
        data, _ = sock.recvfrom(4096)
    except socket.timeout:
        return None
    try:
        return json.loads(data.decode())
    except ValueError:
        return None


def send_tone(asock, ip, K, seconds, seq0=0):
    """440 Hz stereo sine, 240 frames per packet, 200 packets/s. Returns (packets, next seq)."""
    total = int(seconds * RATE / FRAMES)
    seq = seq0
    phase = 0
    t0 = time.perf_counter()
    for i in range(total):
        samples = []
        for _ in range(FRAMES):
            v = int(8000 * math.sin(2 * math.pi * 440 * phase / RATE))
            phase += 1
            samples += [v, v]
        pcm = struct.pack("<%dh" % len(samples), *samples)
        asock.sendto(build_packet(K, seq, time.time_ns() // 1000, pcm), (ip, AUDIO_PORT))
        seq += 1
        # absolute timing: avoids accumulating drift
        delay = t0 + (i + 1) * FRAMES / RATE - time.perf_counter()
        if delay > 0:
            time.sleep(delay)
    return total, seq


def live(args):
    ip = args.ip
    R = Result()
    cs = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    cs.bind(("", 0))
    asock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    pc_id = "pc-" + os.urandom(4).hex()

    print("(a) info")
    info = ask(cs, ip, {"t": "info"})
    R.check("the phone answers info", info is not None)
    if info is None:
        print("No answer: check the IP, the WiFi and that the service is running.")
        return summary(R)
    print("     ", json.dumps(info, ensure_ascii=False))
    R.check("info has awc=1, 16-hex id, audio 5004, ctrl 5006",
            info.get("awc") == 1 and len(info.get("id", "")) == 16 and info.get("audio") == 5004 and info.get("ctrl") == 5006)
    R.check("info t=info with rx/bad/underruns", info.get("t") == "info" and all(k in info for k in ("rx", "bad", "underruns")))
    if not R.check("the phone is UNPAIRED", info.get("paired", "x") == "",
                   "if it is already paired, use 'Forget PC' on the phone"):
        return summary(R)

    print("(b) wrong code")
    wrong = "%06d" % ((int(args.code) + 1) % 1000000)
    n1 = os.urandom(16)
    r = ask(cs, ip, {"t": "pair", "pc": pc_id, "pcname": "PC-PRUEBA", "n1": n1.hex(),
                     "proof": pair_proof(k0_of(wrong), pc_id, n1).hex()})
    R.check("wrong code -> error 'code'", r == {"t": "error", "e": "code"}, f"answer {r}")

    print("(b2) audio signed with a fake key while UNPAIRED: must neither count nor play")
    base = ask(cs, ip, {"t": "info"})
    fake = os.urandom(32)
    for i in range(20):
        asock.sendto(build_packet(fake, i, 0, b"\x00" * FRAMES * 4), (ip, AUDIO_PORT))
        time.sleep(0.005)
    time.sleep(0.3)
    after = ask(cs, ip, {"t": "info"})
    R.check("unpaired: rx does not rise and bad rises",
            after and after["rx"] == base["rx"] and after["bad"] >= base["bad"] + 20,
            f"rx {base['rx']}->{after and after['rx']}, bad {base['bad']}->{after and after['bad']}")

    print("(c) pair with the correct code")
    n1 = os.urandom(16)
    k0 = k0_of(args.code)
    r = ask(cs, ip, {"t": "pair", "pc": pc_id, "pcname": "PC-PRUEBA", "n1": n1.hex(),
                     "proof": pair_proof(k0, pc_id, n1).hex()})
    K = None
    if R.check("answer 'paired'", r and r.get("t") == "paired", f"answer {r}"):
        n2 = bytes.fromhex(r["n2"])
        K = session_key(k0, n1, n2)
        R.check("the phone's proof is valid",
                hmac.compare_digest(bytes.fromhex(r["proof"]), phone_proof(K, n1, n2)))
    if K is None:
        return summary(R)
    r = ask(cs, ip, {"t": "info"})
    R.check("info shows paired = our pc_id", r and r.get("paired") == pc_id, f"paired={r and r.get('paired')}")
    n1b = os.urandom(16)
    r = ask(cs, ip, {"t": "pair", "pc": pc_id, "pcname": "PC-PRUEBA", "n1": n1b.hex(),
                     "proof": pair_proof(k0, pc_id, n1b).hex()})
    R.check("second pair while paired -> error 'already'", r == {"t": "error", "e": "already"}, f"answer {r}")

    print("(c2) address challenge (alive)")
    n = os.urandom(16)
    r = ask(cs, ip, {"t": "alive", "pc": pc_id, "ip": ip, "n": n.hex(), "mac": alive_request_mac(K, pc_id, n, ip).hex()})
    R.check("alive with the phone's IP -> valid MAC", r == {"t": "alive", "mac": alive_mac(K, n, ip).hex()}, f"answer {r}")
    other = "192.0.2.66"
    r = ask(cs, ip, {"t": "alive", "pc": pc_id, "ip": other, "n": n.hex(), "mac": alive_request_mac(K, pc_id, n, other).hex()})
    R.check("alive with a foreign IP -> no answer", r is None, f"answer {r}")

    print(f"(d) audio: {args.seconds} s of signed 440 Hz sine, 200 packets/s x {FRAMES} frames")
    base = ask(cs, ip, {"t": "info"})
    n, seq = send_tone(asock, ip, K, args.seconds)
    time.sleep(0.4)
    after = ask(cs, ip, {"t": "info"})
    got = after["rx"] - base["rx"]
    R.check("the phone counted the valid packets", got >= n * 0.95,
            f"sent {n}, rx +{got}, bad +{after['bad'] - base['bad']}, underruns {after['underruns']}, lost(seq) {after.get('lost')}")

    print("(e) bad packets")
    base = ask(cs, ip, {"t": "info"})
    for i in range(5):  # bad signature
        p = bytearray(build_packet(K, seq + i, 0, b"\x00" * FRAMES * 4))
        p[-1] ^= 0xFF
        asock.sendto(bytes(p), (ip, AUDIO_PORT))
    asock.sendto(build_packet(K, seq + 5, 0, b"\x00" * FRAMES * 4, magic=0xA8), (ip, AUDIO_PORT))  # bad magic
    time.sleep(0.4)
    after = ask(cs, ip, {"t": "info"})
    R.check("bad rose by 6 and rx did not change", after["bad"] - base["bad"] == 6 and after["rx"] == base["rx"],
            f"bad {base['bad']}->{after['bad']}, rx {base['rx']}->{after['rx']}")

    print("(f) unpair")
    if args.keep:
        print("      (--keep: left paired)")
    else:
        r = ask(cs, ip, {"t": "unpair", "pc": pc_id, "mac": "00" * 32})
        R.check("unpair with bad MAC -> error", r and r.get("t") == "error", f"answer {r}")
        r = ask(cs, ip, {"t": "unpair", "pc": pc_id, "mac": unpair_mac(K, pc_id).hex()})
        R.check("correct unpair -> 'unpaired'", r == {"t": "unpaired"}, f"answer {r}")
        r = ask(cs, ip, {"t": "info"})
        R.check("info is back to paired = ''", r and r.get("paired") == "")
    return summary(R)


def summary(R):
    bad = [n for n, ok, _ in R.rows if not ok]
    print("\n==== SUMMARY ====")
    for n, ok, _ in R.rows:
        print(f"  {'OK  ' if ok else 'FAIL'} {n}")
    print("RESULT:", "ALL OK" if not bad else f"{len(bad)} FAILURE(S)")
    return not bad


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("--ip")
    ap.add_argument("--code")
    ap.add_argument("--seconds", type=float, default=5.0)
    ap.add_argument("--keep", action="store_true", help="do not unpair at the end")
    a = ap.parse_args()
    if a.selftest:
        return 0 if selftest() else 1
    if not (a.ip and a.code):
        ap.error("either --selftest, or --ip and --code, is required")
    return 0 if live(a) else 1


if __name__ == "__main__":
    sys.exit(main())
