#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that a site which stores very much doesn't freeze the browser.

Web messengers keep hundreds of thousands of records in IndexedDB. The Hub has to read them before the site can use
them, and Zendia 0.3.0 did so on the thread that answers the UI and all other pages, as well as whenever it started, to
tell how much is stored. From a disk whose files aren't in memory yet that took longer than desktops wait before they
offer to end a program: the browser froze at the first start after the computer's.

This fills the database of a site, starts Zendia with none of it in memory, opens the site next to another one, and
measures how long the other one waits for the Hub.

    Zendia/Tests/Engine/big_site_data.py PREFIX [--records N]

PREFIX is an installed or unpacked Zendia. The check takes about a minute and 500 MB of disk, on a hidden desktop
with a profile of its own.
"""

import argparse
import os
import random
import shutil
import sqlite3
import struct
import sys
import tempfile

from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "Performance"))

import pages  # noqa: E402

from perf import Browser  # noqa: E402
from perf import leave_the_internet  # noqa: E402
from virtual_desktop import Desktop  # noqa: E402

# How long the other site may wait, as a part of the time in which the records are read. That depends on the disk.
LONGEST_WAIT = 0.2

DATABASE = """const request = indexedDB.open('messages', 1);
request.onupgradeneeded = () => request.result.createObjectStore('messages');
request.onerror = () => report('failed', {error: String(request.error)});"""
SEED = f"""<!doctype html><script>{pages.REPORT}{DATABASE}
request.onsuccess = () => {{
    const transaction = request.result.transaction('messages', 'readwrite', {{durability: 'strict'}});
    transaction.objectStore('messages').put('m'.repeat(1000), 1);
    transaction.oncomplete = () => report('seeded', {{}});
}};</script>"""
# NB: The site waits until the other one measures. Its page would else open only after the freeze it has to see.
BIG = f"""<!doctype html><script>{pages.REPORT}setTimeout(() => {{
    const started = performance.now();
    {DATABASE}
    request.onsuccess = () => {{
        const count = request.result.transaction('messages').objectStore('messages').count();
        count.onsuccess = () => report('opened', {{count: count.result, after: performance.now() - started}});
    }};
}}, 4000);</script>"""
# NB: databases() is answered by the thread of the Hub that answers everything else as well.
OTHER = f"""<!doctype html><script>{pages.REPORT}(async () => {{
    let longest = 0, done = false;
    report('measuring', {{}});
    setTimeout(() => done = true, 20000);
    while (!done) {{
        const start = performance.now();
        await indexedDB.databases();
        longest = Math.max(longest, performance.now() - start);
        await new Promise(resolve => setTimeout(resolve, 20));
    }}
    report('waited', {{longest}});
}})();</script>"""


def multiply_records(database: Path, count: int) -> None:
    connection = sqlite3.connect(database)
    row = connection.execute("SELECT * FROM IndexedDBRecords WHERE length(value) > 1000").fetchone()
    storage_key, name, store, key, value, index_keys = row
    first = struct.pack("<d", 1)
    if key.count(first) != 1:
        sys.exit("IndexedDB keys are stored in another way now: this check no longer knows how to make more of them")
    # A site writes its records over months, so they are all over the file.
    numbers = list(range(2, count + 1))
    random.Random(1).shuffle(numbers)
    connection.executemany(
        "INSERT INTO IndexedDBRecords VALUES (?, ?, ?, ?, ?, ?)",
        (
            (storage_key, name, store, key.replace(first, struct.pack("<d", number)), value, index_keys)
            for number in numbers
        ),
    )
    connection.commit()
    connection.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    connection.close()
    forget(database)


def forget(database: Path) -> None:
    """Takes the file out of memory, as it is after the computer started."""
    descriptor = os.open(database, os.O_RDONLY)
    os.fsync(descriptor)
    os.posix_fadvise(descriptor, 0, 0, os.POSIX_FADV_DONTNEED)
    os.close(descriptor)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("prefix", type=Path)
    parser.add_argument("--records", type=int, default=400_000)
    arguments = parser.parse_args()
    prefix = arguments.prefix.resolve()
    leave_the_internet()
    pages.PAGES.update({"/big-seed.html": lambda: SEED, "/big.html": lambda: BIG, "/other.html": lambda: OTHER})
    server = pages.Server()
    # NB: Not in /tmp, which is often in memory: reading from there is never slow.
    home = Path(tempfile.mkdtemp(prefix="zendia-big-site-data-", dir=Path.home() / ".cache"))
    try:
        with Desktop() as desktop:
            browser = Browser(desktop, prefix, home, [server.url("/big-seed.html")])
            try:
                if not server.wait("seeded", 20):
                    print("FAILED: the site could not store its first record")
                    return 1
            finally:
                browser.kill()
            database = next(home.glob("profile/engine/data/Ladybird/Profiles/*/Ladybird.db"))
            multiply_records(database, arguments.records)

            browser = Browser(desktop, prefix, home, [server.url("/other.html", 2), server.url("/big.html")])
            try:
                measuring = server.wait("measuring", 40)
                forget(database)
                opened = server.wait("opened", 60)
                waited = server.wait("waited", 60)
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    if not measuring or not opened or not waited:
        print(f"FAILED: {'the other site' if opened else 'the site with much data'} did not finish")
        return 1
    print(f"The site opened its {opened['count']} records in {opened['after'] / 1000:.1f} s.")
    print(f"Another site waited for the Hub for {waited['longest']:.0f} ms at most.")
    if measuring["t"] > opened["t"] - opened["after"] * 1e6:
        print("FAILED: the site opened its records before the other one measured")
        return 1
    if opened["count"] != arguments.records or waited["longest"] > opened["after"] * LONGEST_WAIT:
        print(f"FAILED: expected {arguments.records} records, and no wait over {LONGEST_WAIT:.0%} of their time")
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
