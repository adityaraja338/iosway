// Fake `dns-sd -R <name> <type> <domain> <port> [key=value ...]` (Bonjour
// registration; the only mode the agent uses). It prints what the real one
// prints ("Registering Service …", then "Got a reply for service <name>.<type>.<domain>.:
// Name now registered and active") and runs until killed.
//
// Recording: unlike the other fakes it does NOT write to $DEVBRIDGE_FAKE_LOG.
// Every agent starts it, asynchronously, right after listening, and a late line
// there would race tests that expect an exact call log. Each call is recorded in
// the fake state instead: state.dnssd = [{ pid, args, at }] (dead pids stay, as
// for caffeinate; check them with pidAlive). Without $DEVBRIDGE_FAKE_STATE
// nothing is recorded.
//
// Behaviour:
//   $DEVBRIDGE_FAKE_FAIL lists dns-sd: recorded, then exits 1 at once.
//   state.missing has dns-sd: exits 127 ("command not found").
//   state.dnssdConflict true: prints "Name in use, please choose another", exits 255.
//   It exits 0 on SIGTERM/SIGINT/SIGHUP, when its parent process is gone (so a
//   killed agent or test never leaves it behind), and after a safety timeout
//   ($DEVBRIDGE_FAKE_DNSSD_MAX_MS, default 30 min).
//
// mDNS responder (for discovery tests): with $DEVBRIDGE_FAKE_MDNS_PORT set it also
// listens on UDP 127.0.0.1:<port> and answers legacy-unicast DNS queries
// (RFC 6762 §6.7) for its registration, from that socket to the query's source:
//   PTR (or ANY) for <type>.<domain>   -> answer PTR <name>.<type>.<domain>, additional
//                                         records SRV (0 0 <port> <host>.local), TXT and
//                                         A 127.0.0.1
//   SRV / TXT / ANY for the instance   -> that record (ANY: both), plus the A record
//   A (or ANY) for <host>.local        -> A 127.0.0.1
// <host> is the name with every run of characters other than A-Z, a-z, 0-9 and
// "-" replaced by "-" ("Test Mac" -> "Test-Mac"). The response keeps the query's
// id and question, sets QR and AA, uses TTL 10 and no name compression. Other
// queries get no answer; junk packets are ignored.
import dgram from 'node:dgram';
import fs from 'node:fs';
import { notInstalled, pidAlive, readState, writeState } from './_lib.js';

const args = process.argv.slice(2);
writeState((s) => ({ dnssd: [...(s.dnssd || []), { pid: process.pid, args, at: Date.now() }] }));
const failing = (process.env.DEVBRIDGE_FAKE_FAIL || '').split(',').map((s) => s.trim());
if (failing.includes('dns-sd')) {
  console.error('error: fake dns-sd was told to fail');
  process.exit(1);
}
const state = readState();
if (state.missing.includes('dns-sd')) notInstalled('dns-sd');

if (args[0] !== '-R' || args.length < 5) {
  console.error(`fake: unsupported dns-sd ${args.join(' ')}`);
  process.exit(1);
}
const [, name, type, domainArg, portArg, ...txt] = args;
const domain = domainArg.replace(/\.$/, '') || 'local';
const port = Number(portArg);

const time = () => new Date().toISOString().slice(11, 23);
const say = (line) => fs.writeSync(1, `${line}\n`); // unbuffered: the agent reads it while we run
say(`Registering Service ${name}.${type}.${domain} port ${port}${txt.length ? ` TXT ${txt.join(' ')}` : ''}`);
say(`DATE: ---${new Date().toDateString()}---`);
say(`${time()}  ...STARTING...`);
if (state.dnssdConflict) {
  say(`${time()}  Got a reply for service ${name}.${type}.${domain}.: Name in use, please choose another`);
  process.exit(255);
}
say(`${time()}  Got a reply for service ${name}.${type}.${domain}.: Name now registered and active`);

const exit = () => process.exit(0);
for (const sig of ['SIGTERM', 'SIGINT', 'SIGHUP']) process.on(sig, exit);
const parent = process.ppid;
setInterval(() => { if (!pidAlive(parent)) exit(); }, 500);
setTimeout(exit, Number(process.env.DEVBRIDGE_FAKE_DNSSD_MAX_MS) || 30 * 60_000);

// ---- the mDNS responder ---------------------------------------------------------

const mdnsPort = Number(process.env.DEVBRIDGE_FAKE_MDNS_PORT);
if (mdnsPort) {
  const T = { A: 1, PTR: 12, TXT: 16, SRV: 33, ANY: 255 };
  // Names are label lists: the instance's first label is the Mac's name, which
  // may itself hold a dot.
  const host = [name.replace(/[^A-Za-z0-9-]+/g, '-'), 'local'];
  const serviceName = [...type.split('.'), ...domain.split('.')];
  const instance = [name, ...serviceName];
  const key = (labels) => labels.map((l) => l.toLowerCase()).join('\0');

  const encodeName = (labels) => Buffer.concat([
    ...labels.map((label) => {
      const b = Buffer.from(label);
      return Buffer.concat([Buffer.from([b.length]), b]);
    }),
    Buffer.from([0]),
  ]);
  const record = (rname, rtype, rdata, cacheFlush = false) => {
    const fixed = Buffer.alloc(10);
    fixed.writeUInt16BE(rtype, 0);
    fixed.writeUInt16BE(cacheFlush ? 0x8001 : 1, 2); // IN
    fixed.writeUInt32BE(10, 4); // legacy unicast: TTL 10 at most
    fixed.writeUInt16BE(rdata.length, 8);
    return Buffer.concat([encodeName(rname), fixed, rdata]);
  };
  const srv = () => {
    const head = Buffer.alloc(6);
    head.writeUInt16BE(0, 0);
    head.writeUInt16BE(0, 2);
    head.writeUInt16BE(port, 4);
    return record(instance, T.SRV, Buffer.concat([head, encodeName(host)]), true);
  };
  const txtRecord = () => record(instance, T.TXT, Buffer.concat(txt.map((kv) => {
    const b = Buffer.from(kv);
    return Buffer.concat([Buffer.from([b.length]), b]);
  })), true);
  const aRecord = () => record(host, T.A, Buffer.from([127, 0, 0, 1]), true);
  const ptr = () => record(serviceName, T.PTR, encodeName(instance));

  // A name at `off` (with compression pointers) -> [labels, offset after it].
  const readName = (buf, off) => {
    const labels = [];
    let end = null;
    for (let jumps = 0; jumps < 32; jumps++) {
      const len = buf[off];
      if (len === undefined) throw new Error('short');
      if (len === 0) return [labels, end ?? off + 1];
      if ((len & 0xc0) === 0xc0) {
        end ??= off + 2;
        off = ((len & 0x3f) << 8) | buf[off + 1];
        continue;
      }
      if (off + 1 + len > buf.length) throw new Error('short');
      labels.push(buf.toString('utf8', off + 1, off + 1 + len));
      off += 1 + len;
    }
    throw new Error('loop');
  };

  const sock = dgram.createSocket('udp4');
  sock.on('error', (err) => console.error(`fake dns-sd: mDNS responder: ${err.message}`));
  sock.on('message', (msg, rinfo) => {
    let questions;
    try {
      if (msg.length < 12 || msg[2] & 0x80) return; // too short, or a response
      const qd = msg.readUInt16BE(4);
      questions = [];
      let off = 12;
      for (let i = 0; i < qd; i++) {
        const [qname, next] = readName(msg, off);
        if (next + 4 > msg.length) return;
        questions.push({ qname, qtype: msg.readUInt16BE(next), raw: msg.subarray(off, next + 4) });
        off = next + 4;
      }
    } catch {
      return; // junk
    }
    const answers = [];
    const additional = [];
    for (const { qname, qtype } of questions) {
      const q = key(qname);
      if (q === key(serviceName) && (qtype === T.PTR || qtype === T.ANY)) {
        answers.push(ptr());
        additional.push(srv(), txtRecord(), aRecord());
      } else if (q === key(instance) && [T.SRV, T.TXT, T.ANY].includes(qtype)) {
        if (qtype !== T.TXT) answers.push(srv());
        if (qtype !== T.SRV) answers.push(txtRecord());
        additional.push(aRecord());
      } else if (q === key(host) && (qtype === T.A || qtype === T.ANY)) {
        answers.push(aRecord());
      }
    }
    if (!answers.length) return;
    const header = Buffer.alloc(12);
    msg.copy(header, 0, 0, 2); // the query's id
    header.writeUInt16BE(0x8400, 2); // QR, AA
    header.writeUInt16BE(questions.length, 4);
    header.writeUInt16BE(answers.length, 6);
    header.writeUInt16BE(0, 8);
    header.writeUInt16BE(additional.length, 10);
    const out = Buffer.concat([header, ...questions.map((q) => q.raw), ...answers, ...additional]);
    sock.send(out, rinfo.port, rinfo.address);
  });
  sock.bind(mdnsPort, '127.0.0.1');
}
