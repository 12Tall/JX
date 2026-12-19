// Independent file-backed SQLite, gzip and SHA-256 peers. No network access.
import assert from 'node:assert/strict';
import {spawnSync, execFileSync} from 'node:child_process';
import {closeSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';

const jx = resolve(process.argv[2]);
const folder = mkdtempSync(join(tmpdir(), 'jx-industrial-'));
const source = [
    'import {readStdin} from "std.io"',
    'import {registerBank, readRegisters, exchange, bankInfo} from "std.device"',
    'import {readHoldingRequest, decodeHoldingResponse} from "std.modbus"',
    'import {sqliteSnapshot, openSnapshot} from "std.db"',
    'import {sha256} from "std.crypto"',
    'import {gzip, gunzip} from "std.compress"',
    'import {logLine} from "std.log"',
    'const raw, err = readStdin(2097152)',
    'if err == null {',
    'const data = JSON.parse(raw)',
].join('\n');

// Use a regular file descriptor for reliable EOF with synchronous child I/O.
function withInput(data, execute) {
    const path = join(folder, 'input');
    writeFileSync(path, data);
    const fd = openSync(path, 'r');
    try {
        return execute({stdio: [fd, 'pipe', 'pipe'], timeout: 30000, maxBuffer: 2 * 1024 * 1024});
    } finally {
        closeSync(fd);
    }
}

function run(body, input, reject) {
    const result = withInput(JSON.stringify(input), options => {
        return spawnSync(jx, ['-e', source + "\n" + body + "\n} else { print(err) }"], {
            ...options, cwd: folder, env: {PATH: '/nonexistent'}, encoding: 'utf8',
        });
    });
    if (result.error) throw result.error;
    if (reject) {
        assert.equal(result.status, 1, result.stderr);
        assert.equal(result.stdout, '');
        assert.match(result.stderr, reject);
        return;
    }
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr, '');
    return result.stdout.trimEnd().split('\n').map(line => JSON.parse(line));
}

function protocol() {
    // Function 03 application data, wrapped in an independently encoded MBAP.
    for (const [id, unit, start, size] of [[0, 0, 0, 1], [42, 17, 107, 3], [65535, 255, 65411, 125]]) {
        const words = Array.from({length: size}, (_, i) => (i * 899 + 555) % 65536);
        const request = Buffer.alloc(12);
        request.writeUInt16BE(id);
        request.writeUInt16BE(6, 4);
        request[6] = unit;
        request[7] = 3;
        request.writeUInt16BE(start, 8);
        request.writeUInt16BE(size, 10);
        const reply = Buffer.alloc(9 + 2 * size);
        request.copy(reply, 0, 0, 8);
        reply.writeUInt16BE(3 + 2 * size, 4);
        reply[8] = 2 * size;
        words.forEach((x, i) => reply.writeUInt16BE(x, 9 + 2 * i));
        const rows = run([
            'const r = readHoldingRequest(data.id,data.unit,data.start,data.words.length)',
            'const d = registerBank(data.unit,data.start,data.words)',
            'print(JSON.stringify(r))',
            'print(JSON.stringify(exchange(d,data.request)))',
            'print(JSON.stringify(decodeHoldingResponse(r,data.reply)))',
            'print(logLine("info","采样.completed",data.unit,data.words.length))',
        ].join('\n'), {id, unit, start, words, request: [...request], reply: [...reply]});
        assert.deepEqual(rows, [[...request], [...reply], words,
            {level: 'info', event: '采样.completed', unit, count: size}]);
    }
    console.log('Modbus/TCP, device and JSON lines: 1, 3 and 125 registers OK');
}

function database() {
    const path = join(folder, 'snapshot.sqlite');
    const words = [0, 555, 65535, 101];
    const [blob] = run('print(JSON.stringify(sqliteSnapshot(registerBank(7,100,data))))', words);
    writeFileSync(path, Buffer.from(blob), {flag: 'wx'});
    const peer = new DatabaseSync(path);
    try {
        console.log('Peer SQLite ' + peer.prepare('select sqlite_version() as v').get().v);
        assert.equal(peer.prepare('pragma integrity_check').get().integrity_check, 'ok');
        const rows = peer.prepare('SELECT unit,address,value FROM registers ORDER BY address').all();
        assert.deepEqual(rows.map(r => [r.unit, r.address, r.value]),
            words.map((value, i) => [7, i + 100, value]));
        peer.exec('DROP TABLE registers; CREATE TABLE registers(unit INTEGER NOT NULL, address INTEGER PRIMARY KEY, value INTEGER NOT NULL)');
        const put = peer.prepare('INSERT INTO registers VALUES(?,?,?)');
        put.run(255, 65535, 1);
        put.run(255, 65534, 65535);
        const read = 'const d = openSnapshot(data)\nprint(JSON.stringify(bankInfo(d)))\nprint(JSON.stringify(readRegisters(d,65534,2)))';
        const values = run(read, [...readFileSync(path)]);
        assert.deepEqual(values, [{unit: 255, first: 65534, count: 2}, [65535, 1]]);
        const reject = () => run('openSnapshot(data)', [...readFileSync(path)], /invalid SQLite/);
        peer.exec('UPDATE registers SET value=65536 WHERE address=65535');
        reject();
        peer.exec('UPDATE registers SET value=1, address=1 WHERE address=65535');
        reject();
        peer.exec('UPDATE registers SET address=65535, unit=2 WHERE address=1');
        reject();
        peer.exec('DROP TABLE registers; CREATE VIEW registers AS SELECT 1 AS unit,2 AS address,3 AS value');
        reject();
        run('openSnapshot(data)', blob.slice(0, -1), /invalid SQLite/);
        run('openSnapshot(data)', blob.concat([1]), /invalid SQLite/);
    } finally {
        peer.close();
    }
    console.log('SQLite: both directions, schema, gaps, units, values and image length OK');
}

const peer = (cmd, args, input) => withInput(input, opts => execFileSync(cmd, args, opts));
const digest = input => peer('sha256sum', [], input).toString('ascii').split(' ')[0];

function archive() {
    const data = Buffer.alloc(131072);
    let state = 17;
    for (let i = 0; i < data.length; ++i) {
        state = (Math.imul(1664525, state) + 1013904223) >>> 0;
        data[i] = state >>> 24;
    }
    const [compressed, hash] = run('print(JSON.stringify(gzip(data)))\nprint(JSON.stringify(sha256(data)))', [...data]);
    assert.equal(hash, digest(data));
    assert.deepEqual(peer('gzip', ['-dc'], Buffer.from(compressed)), data);
    const external = peer('gzip', ['-nc'], data);
    const [decoded] = run('print(JSON.stringify(gunzip(data,131072)))', [...external]);
    assert.deepEqual(Buffer.from(decoded), data);
    const large = Buffer.alloc(262144, 65);
    const repeated = [...peer('gzip', ['-nc'], large)];
    assert.deepEqual(run('print(JSON.stringify(sha256(gunzip(data,262144))))', repeated), [digest(large)]);
    run('print(gunzip(data,262143))', repeated, /output limit/);
    assert.deepEqual(run('let s="A"\nfor i in 0..20 {s+=s}\nprint(JSON.stringify(sha256(s)))', []),
        [digest(Buffer.alloc(1048576, 65))]);
    console.log('gzip and sha256sum: both gzip directions, 256 KiB expansion and 1 MiB digest OK');
}

try {
    protocol();
    database();
    archive();
} finally {
    rmSync(folder, {recursive: true, force: true});
}
