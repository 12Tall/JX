"""One bounded request per isolated process. The wire format contains no SQL."""
import resource
import struct
import sys


def cap(kind, wanted):
    _, hard = resource.getrlimit(kind)
    if hard != resource.RLIM_INFINITY:
        wanted = min(wanted, hard)
    resource.setrlimit(kind, (wanted, wanted))


cap(resource.RLIMIT_AS, 128 * 1024 * 1024)
cap(resource.RLIMIT_CPU, 3)
cap(resource.RLIMIT_CORE, 0)
cap(resource.RLIMIT_FSIZE, 0)


def registers(db, operation, data):
    import sqlite3

    db.execute("PRAGMA trusted_schema=OFF")
    db.execute("PRAGMA temp_store=MEMORY")
    db.setlimit(sqlite3.SQLITE_LIMIT_LENGTH, 4096)
    db.setlimit(sqlite3.SQLITE_LIMIT_SQL_LENGTH, 4096)
    db.setlimit(sqlite3.SQLITE_LIMIT_ATTACHED, 0)
    db.setlimit(sqlite3.SQLITE_LIMIT_COLUMN, 16)
    if hasattr(db, "setconfig") and hasattr(sqlite3, "SQLITE_DBCONFIG_DEFENSIVE"):
        db.setconfig(sqlite3.SQLITE_DBCONFIG_DEFENSIVE, True)
    if operation == "pack":
        unit, start = struct.unpack(">BH", data[:3])
        values = struct.iter_unpack(">H", data[3:])
        with db:
            db.execute("CREATE TABLE registers(unit INTEGER NOT NULL, "
                       "address INTEGER PRIMARY KEY, value INTEGER NOT NULL)")
            db.executemany("INSERT INTO registers VALUES(?, ?, ?)",
                           ((unit, start+i, v) for i, (v,) in enumerate(values)))
        return db.serialize()

    if not data.startswith(b"SQLite format 3\x00") or len(data) < 512:
        raise ValueError()
    page = int.from_bytes(data[16:18], "big")
    if page == 1:
        page = 65536
    if not 512 <= page <= 65536 or page & (page-1) or len(data) % page:
        raise ValueError()
    if data[18:20] != b"\x01\x01" or int.from_bytes(data[28:32], "big") * page != len(data):
        raise ValueError()
    db.deserialize(data)
    db.execute("PRAGMA query_only=ON")
    db.execute("PRAGMA trusted_schema=OFF")
    if db.execute("SELECT type, name FROM sqlite_schema LIMIT 2").fetchall() != [
            ("table", "registers")]:
        raise ValueError()
    if db.execute("PRAGMA main.table_list('registers')").fetchone()[2] != "table":
        raise ValueError()
    columns = db.execute("PRAGMA main.table_xinfo('registers')").fetchall()
    if [(c[1], c[2], c[5], c[6]) for c in columns] != [
            ("unit", "INTEGER", 0, 0), ("address", "INTEGER", 1, 0),
            ("value", "INTEGER", 0, 0)]:
        raise ValueError()
    if db.execute("PRAGMA quick_check(1)").fetchone() != ("ok",):
        raise ValueError()
    buf = bytearray()
    rows = db.execute("SELECT unit,address,value FROM registers ORDER BY address LIMIT 4097")
    for i, (unit, address, value) in enumerate(rows):
        if i >= 4096 or any(type(x) is not int for x in (unit, address, value)):
            raise ValueError()
        if i == 0:
            station, start = unit, address
            buf.extend(struct.pack(">BH", station, start))
        if unit != station or address != start + i or address > 65535:
            raise ValueError()
        buf.extend(struct.pack(">H", value))
    if not buf:
        raise ValueError()
    return buf


def run(operation, data, limit):
    if operation == "sha256":
        import hashlib
        return hashlib.sha256(data).hexdigest().encode("ascii")
    if operation in ("gzip", "gunzip"):
        import zlib
        if operation == "gzip":
            stream = zlib.compressobj(6, zlib.DEFLATED, 31)
            return stream.compress(data) + stream.flush()
        stream = zlib.decompressobj(31)
        try:
            result = stream.decompress(data, limit + 1)
        except zlib.error:
            sys.exit(21)
        if len(result) > limit or stream.unconsumed_tail:
            sys.exit(22)
        if not stream.eof or stream.unused_data:
            sys.exit(21)
        return result
    if operation in ("pack", "unpack"):
        import sqlite3
        if (not hasattr(sqlite3.Connection, "serialize") or
                not hasattr(sqlite3.Connection, "deserialize") or
                not hasattr(sqlite3.Connection, "setlimit") or
                sqlite3.sqlite_version_info < (3, 37, 0)):
            sys.exit(20)
        db = sqlite3.connect(":memory:")
        try:
            return registers(db, operation, data)
        except (sqlite3.Error, ValueError, struct.error, OverflowError):
            sys.exit(23)
        finally:
            db.close()
    sys.exit(20)


try:
    limit = int(sys.argv[2])
    result = run(sys.argv[1], sys.stdin.buffer.read(), limit)
    if len(result) > limit:
        sys.exit(22)
    sys.stdout.buffer.write(result)
except ImportError:
    sys.exit(20)
