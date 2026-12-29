"""Reads a borg 1.4 repository for the Canopus app, on borg's own modules. Never writes to it.

One request per line on standard input, as JSON. Each answer is a line of JSON on standard output; when it has "len",
that many bytes follow. A failed request is answered with "error" and leaves the process ready for the next one.

  {"op": "hello", "url": U, "ended": [[pid, time], ...]} -> {"borg": version}   "ended": earlier readers that were killed
  {"op": "open", "lock_wait": S, "fresh": B, "budget": S, "gap": S} -> {"repo": hex id, "held": seconds, "holds": [...]}
                                             takes borg's shared lock; or {"wait": seconds} when that is too soon after the
                                             last release
  {"op": "archives"}                      -> {"archives": [[name, hex id, time in ns], ...]}   from a fresh manifest
  {"op": "archive", "id": I}              -> {"name", "host", "user", "len"} + ids of the pieces of its file list
  {"op": "fetch", "ids": [I, ...]}        -> {"len"} + bytes, once per id; "error" ends the list
  {"op": "attrs", "root": F, "len": N}    + N bytes of file entries -> {"failed": [[number, text, made], ...]}   lets go of the lock first
  {"op": "release"}                       -> {"holds": [seconds, ...]}   lets go of the lock

Another borg tries for the lock every 0.2 seconds, for one second in all unless told otherwise, and must find it free
once. A hold lasts from taking the lock until it has been free for "gap" seconds, more than 0.2, without a break: a
release and a new take in quick succession count as one. Once a hold is "budget" seconds old, the next take waits until
the lock has been free that long. The app chooses both. "holds" are the ages of the holds at each release since they
were last told.

The lock is also let go LINGER seconds after the last request or at the end of its budget, at the end of input, and on
SIGTERM. An app that does
not take an answer for STALL seconds does not keep the lock either: the rest of the answer is read, the lock let go, and
the answer waits in memory.

When it cannot give the lock up for RELEASE seconds, it ends at once with status 1: borg removes the lock of a dead
process. A `borg serve` that cannot does the same by ending with its connection.

The process ends by itself after IDLE_LIFE seconds without a request, after the answer that the passphrase or key is
wrong, and without an answer when there is another repository at the place than before.
"""
import base64
import calendar
import collections
import ctypes
import json
import os
import select
import signal
import stat
import sys
import threading
import time
from types import SimpleNamespace

LINGER = 0.3
# The least time for the next request to arrive, when the budget is used up.
ARRIVE = 0.1
STALL = 0.3
RELEASE = 2.0
SPARE_LIFE = 60
IDLE_LIFE = 120

# This process holds the passphrase and the key: no core dump, and no other program of the user may look into it.
PR_SET_DUMPABLE = 4
if ctypes.CDLL(None, use_errno=True).prctl(PR_SET_DUMPABLE, 0, 0, 0, 0):
    raise OSError(ctypes.get_errno(), 'prctl')

wire_in = os.dup(0)


class Answers:
    """The way back to the app. Waits for it STALL seconds in all per request, then keeps the rest for `finish`."""

    def __init__(self, fd):
        os.set_blocking(fd, False)
        self.fd = fd
        self.queue = collections.deque()
        self.size = self.waited = 0

    def write(self, data):
        self.queue.append(memoryview(data))
        self.size += len(data)
        if self.size > 1 << 16:
            self.send(STALL)

    def send(self, limit=None):
        """Sends what is queued. Returns whether all of it is gone before the limit."""
        while self.queue:
            try:
                sent = os.write(self.fd, self.queue[0])
            except BlockingIOError:
                left = None if limit is None else limit - self.waited
                if left is not None and left <= 0:
                    return False
                begin = time.monotonic()
                select.select([], [self.fd], [], left)
                self.waited += time.monotonic() - begin
                continue
            self.size -= sent
            self.queue[0] = self.queue[0][sent:]
            if not self.queue[0]:
                self.queue.popleft()
        return True

    def finish(self, release):
        """Sends all of it, and calls `release` before waiting for long."""
        if not self.send(STALL):
            release()
            self.send()
        self.waited = 0


wire_out = Answers(os.dup(1))
os.dup2(os.open(os.devnull, os.O_RDONLY), 0)
os.dup2(2, 1)


class Tail:
    """Keeps the end of what borg and ssh print, for the detail of an error."""
    encoding = 'utf-8'
    errors = 'replace'
    text = ''

    def write(self, s):
        self.text = (self.text + s)[-2000:]
        return len(s)

    def flush(self):
        pass

    def isatty(self):
        return False

    def take(self):
        s, self.text = self.text, ''
        return s.strip()


os.umask(0o077)
tail = sys.stderr = Tail()

import borg  # noqa: E402
import borg.crypto.key as borg_key  # noqa: E402
import borg.locking  # noqa: E402
import borg.platform as platform  # noqa: E402
import borg.repository  # noqa: E402
from borg.helpers import parse_timestamp
from borg.archive import Archive  # noqa: E402
from borg.archiver import Archiver  # noqa: E402
from borg.cache import SecurityManager  # noqa: E402
from borg.crypto.file_integrity import FileIntegrityError, IntegrityCheckedFile  # noqa: E402
from borg.hashindex import NSIndex  # noqa: E402
from borg.helpers import Location, Manifest, NoManifestError, bin_to_hex, hex_to_bin, msgpack  # noqa: E402
from borg.item import Item  # noqa: E402
from borg.logger import setup_logging  # noqa: E402
from borg.remote import RemoteRepository  # noqa: E402
from borg.repository import Repository  # noqa: E402


class Refused(Exception):
    """Something that would write to the repository was about to happen."""


class NeedsRecovery(Exception):
    """The repository's own index is behind its data. Borg would repair it by writing."""


class NeedsPassphrase(Exception):
    pass


class NotOpen(Exception):
    """The lock was let go because the next request took too long to come."""


def no_prompt(prompt):
    raise NeedsPassphrase()


borg_key.Passphrase.getpass = no_prompt


class OwnLocks:
    """What borg's locking sees in place of `borg.platform`: every lock belongs to someone alive, except those of
    readers that this app started and saw end.

    Borg takes a lock for stale when its process number is unused here. A backup in a container has the same host name
    and process numbers of its own, so for a lock of anybody else that proves nothing. For the same reason a lock with
    the number of an ended reader is only that reader's if it was written while the reader was there.
    """
    ended = {}  # process number: when it ended, as time.time()
    written = 0  # when the locks were written that borg asks about now

    def get_process_id(self):
        return platform.get_process_id()

    def process_alive(self, host, pid, thread):
        ours = host == platform.hostid and thread == 0 and self.written <= self.ended.get(pid, 0)
        return not ours or platform.local_pid_alive(pid)


own_locks = borg.locking.platform = OwnLocks()


class DatedRoster(borg.locking.LockRoster):
    def load(self):
        try:
            own_locks.written = os.stat(self.path).st_mtime
        except OSError:
            own_locks.written = time.time()
        return super().load()


class DatedExclusiveLock(borg.locking.ExclusiveLock):
    def kill_stale_lock(self):
        try:
            own_locks.written = max((f.stat().st_mtime for f in os.scandir(self.path)), default=0)
        except OSError:
            own_locks.written = time.time()
        return super().kill_stale_lock()


borg.locking.LockRoster = DatedRoster
borg.locking.ExclusiveLock = DatedExclusiveLock


class TimedLock(borg.locking.Lock):
    """Borg's lock, with the time it was taken."""
    taken = None

    def acquire(self, *args, **kwargs):
        super().acquire(*args, **kwargs)
        self.taken = time.monotonic()
        return self


borg.repository.Lock = TimedLock


def refuse(name):
    def method(self, *args, **kwargs):
        raise Refused(name)
    return method


class LocalReader(Repository):
    """A repository in a folder, with everything that writes taken out."""
    # The index read last, and which one it is. Loading a large one takes a good part of a second, with the lock held.
    # Each backup writes a new one with a new number, and nothing here changes it.
    loaded = (None, None)

    for _name in ('create', 'save_config', 'save_key', 'commit_nonce_reservation', 'destroy', 'break_lock', 'commit',
                  'write_index', 'compact_segments', 'check', 'put', 'delete'):
        locals()[_name] = refuse(_name)

    def prepare_txn(self, transaction_id, do_cleanup=True):
        raise NeedsRecovery()

    def replay_segments(self, index_transaction_id, segments_transaction_id):
        raise NeedsRecovery()

    def open_index(self, transaction_id, auto_recover=True):
        # Borg's version deletes an index it cannot read and builds a new one.
        if transaction_id is None:
            return NSIndex()
        path = os.path.join(self.path, 'index.%d' % transaction_id)
        try:
            st = os.stat(path)
            this = (self.id, path, st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns)
            if LocalReader.loaded[0] == this:
                return LocalReader.loaded[1]
            LocalReader.loaded = (None, None)
            with IntegrityCheckedFile(path, write=False,
                                      integrity_data=self._read_integrity(transaction_id, b'index')) as fd:
                index = NSIndex.read(fd)
            LocalReader.loaded = (this, index)
            return index
        except (ValueError, OSError, FileIntegrityError):
            raise NeedsRecovery() from None

    def connect(self):
        pass

    def __bool__(self):
        return True  # Otherwise Python would ask for the number of objects.

    def start(self, lock_wait):
        """Takes the lock and opens the repository. Returns when the lock was taken."""
        self.lock_wait = lock_wait
        self.__enter__()
        # To give a shared lock up, borg needs the exclusive one for a moment. This is how long it tries, and how often.
        self.lock._lock.timeout, self.lock._lock.sleep = RELEASE, 0.05
        return self.lock.taken

    def left_behind(self):
        """Whether a lock of this process is there. Asked when it should have none."""
        path = os.path.join(self.path, 'lock')
        host, pid, thread = platform.get_process_id()
        if os.path.exists(os.path.join(path + '.exclusive', '%s.%d-%x' % (host, pid, thread))):
            return True
        try:
            with open(path + '.roster') as f:
                return [host, pid, thread] in json.load(f).get('shared', [])
        except FileNotFoundError:
            return False
        except (OSError, ValueError):
            return True  # Not known.


class RemoteReader(RemoteRepository):
    """A repository behind `borg serve`. Only the calls in ALLOWED are ever sent.

    Connecting and opening are apart: a connection without an open repository holds no lock.
    """
    ALLOWED = frozenset(('negotiate', 'open', 'get', 'load_key'))
    held_back = None
    going = False

    def __bool__(self):
        return True

    def call_many(self, cmd, calls, *args, **kwargs):
        calls = list(calls)
        if cmd not in self.ALLOWED:
            raise Refused(cmd)
        if cmd == 'open' and any(c.get(k) for c in calls for k in ('create', 'exclusive', 'append_only')):
            raise Refused('open for writing')
        return super().call_many(cmd, calls, *args, **kwargs)

    def open(self, **kwargs):
        if self.going:
            return super().open(**kwargs)
        self.held_back = kwargs

    def start(self, lock_wait):
        self.going = True
        # The server does not say when it took the lock, so a wait for it counts as well.
        begin = time.monotonic()
        self.id = self.open(**dict(self.held_back, lock_wait=lock_wait))
        return begin


class Snapshot:
    """What borg needs of a repository to check its key and list its archives, taken while it was locked."""
    def __init__(self, repo, with_key):
        self.id, self.id_str, self._location = repo.id, repo.id_str, repo._location
        try:
            self.manifest = repo.get(Manifest.MANIFEST_ID)
        except Repository.ObjectNotFound:
            raise NoManifestError from None
        self.key = repo.load_key() if with_key else None

    def get(self, id):
        if id != Manifest.MANIFEST_ID:
            raise Refused('get')
        return self.manifest

    def load_key(self):
        return self.key


def row_time(ts):
    return calendar.timegm(ts.utctimetuple()) * 10 ** 9 + ts.microsecond * 1000


def shown(name):
    return name.encode('utf-8', 'surrogateescape').decode('utf-8', 'replace')


class Reader:
    def __init__(self):
        self.repo = self.key = self.key_of = self.manifest = self.spare = None
        self.since = self.budget = 0
        self.freed = float('-inf')
        self.gap = 0.3
        self.holds = []
        self.spent = False

    # The connection

    def make(self):
        if self.location.proto == 'ssh':
            return RemoteReader(self.location, args=self.args)
        return LocalReader(self.location.path, exclusive=False)

    def prepare_spare(self):
        """Connects to the server ahead of the next open, which takes most of the time of opening."""
        if self.location.proto != 'ssh' or self.spare:
            return
        spare = SimpleNamespace(repo=None)

        def connect():
            try:
                spare.repo = self.make()
            except Exception:
                pass  # The next open connects by itself and reports the reason.
        spare.thread = threading.Thread(target=connect, daemon=True)
        spare.thread.start()
        self.spare = spare

    def take_spare(self):
        spare, self.spare = self.spare, None
        if spare:
            spare.thread.join()
            if spare.repo and spare.repo.p.poll() is None:
                return spare.repo
            self.end(spare.repo)

    def end(self, repo):
        if repo is not None:
            try:
                repo.close()
            except Exception:
                # A lock of a process that lives stays for good. Once this one is dead, any borg on this computer removes
                # it, and so does the next reader of the app. The status says that there may be one.
                if isinstance(repo, LocalReader) and repo.left_behind():
                    os._exit(1)

    def too_soon(self):
        """How long the lock has yet to stay free, when the hold has had its time."""
        now = time.monotonic()
        if now - self.since < self.budget:
            return 0
        return max(0, self.freed + self.gap - now)

    def open(self, lock_wait):
        """Takes the lock. Returns the seconds to wait before asking again, when the last release was too recent."""
        if self.repo:
            return 0
        if self.too_soon():
            return self.too_soon()
        self.take(lock_wait)
        if self.key and self.key_of != self.repo.id:
            raise SystemExit  # Another repository is at this place now. The passphrase can be read only once.
        if not self.key:
            # Making the key from the passphrase takes time by design, and needs no lock.
            snapshot = Snapshot(self.repo, True)
            self.release()
            self.spent = True
            self.load(snapshot)
            self.key_of = snapshot.id
            time.sleep(self.too_soon())
            self.take(lock_wait)
        return 0

    def take(self, lock_wait):
        repo = self.take_spare() or self.make()
        until = time.monotonic() + lock_wait
        try:
            while True:
                try:
                    begin = repo.start(min(0.5, lock_wait))
                    break
                except borg.locking.LockTimeout:
                    if time.monotonic() >= until:
                        raise
        except BaseException as e:
            if isinstance(e, borg.locking.LockTimeout) and isinstance(repo, RemoteReader):
                self.spare = SimpleNamespace(repo=repo, thread=threading.Thread(target=lambda: None))
                self.spare.thread.start()
            else:
                self.end(repo)
            raise
        self.repo = repo
        own_locks.ended = {}  # Their locks are gone now, and the numbers may be somebody else's one day.
        if begin - self.freed >= self.gap:
            self.since = begin
        # For tests: a large index, or a slow disk or server.
        time.sleep(float(os.environ.get('BACKUPS_TEST_SLOW_OPEN', 0)))
        self.prepare_spare()

    def load(self, snapshot):
        self.manifest, self.key = Manifest.load(snapshot, (Manifest.Operation.READ,), key=self.key)
        SecurityManager(snapshot).assert_secure(self.manifest, self.key)

    def release(self):
        if self.repo:
            self.end(self.repo)
            self.freed = time.monotonic()
            self.holds.append(self.freed - self.since)
            self.repo = self.manifest = None

    def told(self):
        holds, self.holds = self.holds, []
        return holds

    def idle(self):
        """How long to keep the lock without a request."""
        return max(ARRIVE, min(LINGER, self.since + self.budget - time.monotonic()))

    def drop(self):
        self.release()
        spare, self.spare = self.spare, None
        if spare:
            spare.thread.join()
            self.end(spare.repo)

    # The requests

    def op_hello(self, r):
        own_locks.ended = dict(r['ended'])
        self.location = Location(r['url'])
        self.args = Archiver().parse_args(['list', r['url']]) if self.location.proto == 'ssh' else None
        answer(borg=borg.__version__)

    def op_open(self, r):
        self.budget, self.gap = r['budget'], r['gap']
        if self.repo and (r['fresh'] or time.monotonic() - self.since > self.budget):
            self.release()
        wait = self.open(r['lock_wait'])
        if wait:
            answer(wait=wait, holds=self.told())
        else:
            answer(repo=bin_to_hex(self.repo.id), held=time.monotonic() - self.since, holds=self.told())

    def op_archives(self, r):
        if self.manifest is None:
            self.load(Snapshot(self.repo, False))
        answer(archives=[[shown(a.name), bin_to_hex(a.id), row_time(a.ts)] for a in self.manifest.archives.list()])

    def op_archive(self, r):
        i = hex_to_bin(r['id'])
        data = self.key.decrypt(i, self.repo.get(i))
        meta, _, _ = self.key.unpack_and_verify_archive(data, force_tam_not_required=True)
        if meta[b'version'] != 1:
            raise ValueError('archive version %r' % meta[b'version'])
        name, host, user = (shown(meta[k].decode('utf-8', 'surrogateescape'))
                            for k in (b'name', b'hostname', b'username'))
        ended = meta.get(b'time_end')
        end = row_time(parse_timestamp(ended.decode())) if ended else None
        answer(b''.join(meta[b'items']), name=name, host=host, user=user, end=end)

    def op_fetch(self, r):
        ids = [hex_to_bin(i) for i in r['ids']]
        for i, data in zip(ids, self.repo.get_many(ids)):
            answer(self.key.decrypt(i, data))

    def op_attrs(self, r):
        self.release()
        data = read_bytes(r['len'])
        failed = []
        # What Archive.restore_attrs needs of an archive.
        archive = SimpleNamespace(numeric_ids=False, noflags=False, noacls=False, noxattrs=False)
        unpacker = msgpack.Unpacker(use_list=False, max_buffer_size=1 << 30)
        unpacker.feed(data)
        root = os.fsencode(base64.b64decode(r['root']))
        for n, entry in enumerate(unpacker):
            there = False
            try:
                item = Item(internal_dict=entry)
                path = os.path.join(os.fsdecode(root), item.path)
                kind = stat.S_IFMT(item.mode)
                there = kind in (stat.S_IFREG, stat.S_IFDIR)
                if kind == stat.S_IFREG:
                    with open(os.open(path, os.O_RDONLY | os.O_NOFOLLOW), 'rb') as f:
                        Archive.restore_attrs(archive, path, item, fd=f.fileno())
                    continue
                if kind == stat.S_IFLNK:
                    os.symlink(item.source, path)
                elif kind == stat.S_IFIFO:
                    os.mkfifo(path)
                elif kind in (stat.S_IFCHR, stat.S_IFBLK):
                    os.mknod(path, item.mode, item.rdev)
                elif kind != stat.S_IFDIR:
                    raise ValueError('unknown kind of file')
                there = True
                Archive.restore_attrs(archive, path, item, symlink=kind == stat.S_IFLNK)
            except Exception as e:
                failed.append([n, getattr(e, 'strerror', None) or str(e), there])
        answer(failed=failed)

    def op_release(self, r):
        self.release()
        answer(holds=self.told())


def answer(data=None, **fields):
    if data is not None:
        fields['len'] = len(data)
    wire_out.write(json.dumps(fields).encode() + b'\n')
    if data is not None:
        wire_out.write(data)


pending = b''


def read_more():
    global pending
    data = os.read(wire_in, 1 << 20)
    if not data:
        raise EOFError
    pending += data


def read_line():
    global pending
    line, _, pending = pending.partition(b'\n')
    return line


def read_bytes(n):
    global pending
    parts, have = [pending], len(pending)
    while have < n:
        data = os.read(wire_in, 1 << 20)
        if not data:
            raise EOFError
        parts.append(data)
        have += len(data)
    whole = b''.join(parts)
    pending = whole[n:]
    return whole[:n]


NEEDS_REPO = ('archives', 'archive', 'fetch')


def leave(*_):
    raise SystemExit


def main():
    setup_logging(level='warning')
    for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(s, leave)
    reader = Reader()
    try:
        while True:
            while b'\n' not in pending:
                wait = reader.idle() if reader.repo else SPARE_LIFE if reader.spare else IDLE_LIFE
                if select.select([wire_in], [], [], wait)[0]:
                    read_more()
                elif reader.repo:
                    reader.release()
                elif reader.spare:
                    reader.drop()
                else:
                    return
            r = json.loads(read_line())
            tail.take()
            try:
                if r['op'] in NEEDS_REPO and not reader.repo:
                    raise NotOpen()
                getattr(reader, 'op_' + r['op'])(r)
            except EOFError:
                raise
            except Exception as e:
                text = str(e) or type(e).__name__
                printed = tail.take()
                answer(error=type(e).__name__, code=getattr(e, 'exit_mcode', None), text=text, printed=printed)
                if not isinstance(e, Repository.ObjectNotFound):
                    reader.release()
                if reader.spent and not reader.key:
                    return  # The passphrase was wrong, or the like. The next process gets it anew.
            finally:
                wire_out.finish(reader.release)
    except (EOFError, BrokenPipeError, SystemExit):
        pass
    finally:
        reader.drop()


main()
