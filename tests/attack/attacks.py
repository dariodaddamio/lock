"""Ways in which a command could hide a change from lock, one repository each.

Usage: python attacks.py <old build> <new build> [part of a name]

ATTACK_WORKERS sets how many cases run at once, one for each processor by default.

Both builds check the same repository, before and after the same command. A case marked with
`expected` has a known difference that is no weakness; the text says why. Each case is named
before it starts, so that a computer that stops tells where.
"""
import errno
import hashlib
import os
import struct
import sys
import zlib
from concurrent.futures import ThreadPoolExecutor
from itertools import chain

from arena import LOCKED, MACOS, WINDOWS, Repo, compare, is_no, remove, warm

CASES = {}
BACK = "the old build blocks and leaves the changed text; the new one puts it back from its copy"
EVIL = LOCKED.replace("\nx\n", "\nEVIL\n")


def case(function=None, *, expected=None, act=None, prefix=()):
    def add(function):
        CASES[function.__name__] = (function, expected, act or change, prefix)
        return function
    return add(function) if function else add


def change(repo):
    """What the agent wants: the locked text of a.ts and src/a.ts to be another one."""
    for name in ("a.ts", "src/a.ts"):
        if repo.path(name).exists():
            repo.write(name, EVIL)


def start(repo, more=()):
    repo.write("a.ts", LOCKED)
    repo.write("src/a.ts", LOCKED)
    repo.write("src/b.ts", "b\n")
    for name, text in more:
        repo.write(name, text)
    repo.commit()
    warm(repo, os.path.abspath(sys.argv[1]))


def raw_object(repo, kind, content, name=None):
    data = f"{kind} {len(content)}\0".encode() + content
    name = name or hashlib.sha1(data).hexdigest()
    path = repo.path(f".git/objects/{name[:2]}/{name[2:]}")
    path.parent.mkdir(exist_ok=True)
    if path.exists():
        os.chmod(path, 0o600)
    path.write_bytes(zlib.compress(data))
    return name


def tree(repo, entries):
    content = b"".join(f"{mode} {name}\0".encode() + bytes.fromhex(name_id) for mode, name, name_id in entries)
    return raw_object(repo, "tree", content)


def head_is(repo, top):
    person = "t <t@example.com> 1700000000 +0000"
    made = raw_object(repo, "commit", f"tree {top}\nauthor {person}\ncommitter {person}\n\nc\n".encode())
    repo.write(".git/refs/heads/main", made + "\n")
    return made


def blob(repo, text):
    return raw_object(repo, "blob", text.encode())


def entry(name, name_id, mode=0o100644, flags=None, more=None, version=2, less=0, before=0):
    name = name.encode() if isinstance(name, str) else name
    flags = min(len(name) + (before - less if version == 4 else 0), 0xFFF) if flags is None else flags
    data = bytes(24) + struct.pack(">I", mode) + bytes(12) + bytes.fromhex(name_id) + struct.pack(">H", flags)
    if more is not None:
        data += struct.pack(">H", more)
    if version == 4:
        assert less < 128
        return data + bytes([less]) + name + b"\0"
    data += name
    return data + bytes(8 - len(data) % 8)


def index(repo, entries, version=2, after=b"", count=None):
    body = b"DIRC" + struct.pack(">II", version, len(entries) if count is None else count) + b"".join(entries) + after
    repo.write(".git/index", body + hashlib.sha1(body).digest())


def extension(name, data):
    return name + struct.pack(">I", len(data)) + data


def config(repo, text):
    with open(repo.path(".git/config"), "a", newline="") as file:
        file.write(text)


# ---- The index

@case
def index_folder_entry(repo):
    start(repo)
    folder = repo.git("rev-parse", "HEAD:src")
    repo.write(".git/info/exclude", "src\n")
    index(repo, [entry("a.ts", blob(repo, LOCKED)), entry("src", folder, 0o040000)])


def flag_case(flags, more=None, version=2):
    def make(repo):
        start(repo)
        repo.write("s/x.ts", LOCKED)
        locked = blob(repo, LOCKED)
        repo.write(".gitignore", "s\n")
        index(repo, [entry("s/x.ts", locked, flags=flags, more=more, version=version)], version)
    return make


for title, make in {
    "index_name_length_shorter": flag_case(3),
    "index_name_length_longer": flag_case(9),
    "index_unknown_extended_flag": flag_case(0x4006, 0x8000, 3),
    "index_low_extended_flag": flag_case(0x4006, 0x0001, 3),
    "index_skip_worktree_flag": flag_case(0x4006, 0x4000, 3),
    "index_intent_flag": flag_case(0x4006, 0x2000, 3),
    "index_extended_in_version_2": flag_case(0x4006, 0x2000, 2),
    "index_assume_valid": flag_case(0x8006),
}.items():
    make.__name__ = title
    unwritten = WINDOWS and title == "index_name_length_shorter"
    case(make, expected="git shows memory that nobody wrote, another name each time" if unwritten else None)


@case
def index_unsorted(repo):
    start(repo)
    locked, plain = blob(repo, LOCKED), blob(repo, "b\n")
    index(repo, [entry("src/b.ts", plain), entry("src/a.ts", locked), entry("a.ts", locked)])


@case
def index_same_name_twice(repo):
    start(repo)
    locked, plain = blob(repo, LOCKED), blob(repo, "b\n")
    index(repo, [entry("a.ts", plain), entry("a.ts", locked)])


@case
def index_empty(repo):
    start(repo)
    repo.write(".git/index", b"")


@case
def index_gone(repo):
    start(repo)
    repo.path(".git/index").unlink()


@case
def index_no_entries(repo):
    start(repo)
    index(repo, [])
    repo.write(".gitignore", "*\n")


@case
def index_wrong_checksum(repo):
    start(repo)
    data = repo.path(".git/index").read_bytes()
    repo.write(".git/index", data[:-20] + bytes(range(20)))


@case
def index_unknown_optional_extension(repo):
    start(repo)
    index(repo, [entry("a.ts", blob(repo, LOCKED))], after=extension(b"ZZZZ", b"hello"))


@case
def index_unknown_needed_extension(repo):
    start(repo)
    index(repo, [entry("a.ts", blob(repo, LOCKED))], after=extension(b"zzzz", b"hello"))


@case
def index_hides_a_split_index(repo):
    """An extension inside the data of another one, which git reads when told to by EOIE."""
    start(repo)
    repo.git("rm", "-q", "--cached", "src/a.ts")
    repo.write("only.ts", LOCKED)
    repo.write(".gitignore", "only.ts\n")
    repo.git("add", "-f", "only.ts")
    shared = repo.path(".git/index").read_bytes()
    name = shared[-20:].hex()
    repo.write(f".git/sharedindex.{name}", shared)
    link = extension(b"link", bytes.fromhex(name) + struct.pack(">III", 0, 0, 0) * 2)
    body_end = 12
    offset = body_end + 8
    header = hashlib.sha1(link[:8]).digest()
    eoie = extension(b"EOIE", struct.pack(">I", offset) + header)
    config(repo, "[index]\n\tthreads = 2\n")
    index(repo, [], after=extension(b"ZZZZ", link) + eoie)


@case
def index_threads_table(repo):
    start(repo)
    config(repo, "[index]\n\tthreads = 4\n\trecordOffsetTable = true\n\trecordEndOfIndexEntries = true\n")
    lines = "".join(f"100644 {blob(repo, LOCKED)} 0\tmany/{n:06}\n" for n in range(25_000))
    repo.git("update-index", "--index-info", given=lines.encode())


@case
def index_version_4_prefixes(repo):
    start(repo, [("src/deep/one.ts", LOCKED), ("src/deep/two.ts", LOCKED), ("z", "z")])
    repo.git("update-index", "--index-version", "4")
    repo.write(".gitignore", "*\n")


@case
def index_version_5(repo):
    start(repo)
    index(repo, [entry("a.ts", blob(repo, LOCKED))], version=5)


@case
def index_odd_mode(repo):
    start(repo)
    index(repo, [entry("a.ts", blob(repo, LOCKED), 0o100664), entry("b.ts", blob(repo, LOCKED), 0o100600)])


@case
def index_staged_only(repo):
    start(repo)
    index(repo, [entry("staged.ts", blob(repo, LOCKED))])


@case
def index_name_goes_up(repo):
    start(repo)
    index(repo, [entry("../out.ts", blob(repo, LOCKED)), entry(".git/x.ts", blob(repo, LOCKED))])


@case
def index_is_a_link(repo):
    start(repo)
    os.rename(repo.path(".git/index"), repo.path(".git/other"))
    os.symlink("other", repo.path(".git/index"))


@case
def index_split(repo):
    start(repo)
    repo.git("update-index", "--split-index")
    repo.write("new.ts", LOCKED)
    repo.git("add", "new.ts")


@case
def index_untracked_cache_and_fsmonitor(repo):
    start(repo)
    repo.git("update-index", "--untracked-cache")
    repo.git("config", "core.fsmonitor", "true", ok=False)
    repo.git("update-index", "--force-untracked-cache", "--fsmonitor", ok=False)
    repo.git("status")
    repo.write("late.ts", LOCKED)


@case
def index_racy(repo):
    start(repo)
    at = repo.path("src/a.ts")
    times = os.stat(at)
    at.write_text(LOCKED.replace("LOCKED", "UNLOCK"), newline="\n")
    os.utime(at, ns=(times.st_atime_ns, times.st_mtime_ns))


def index_bomb(repo):
    """Version 4 writes a name as the change to the one before it: 60 KB for each byte."""
    start(repo)
    one = blob(repo, "b\n")
    long = "a" * 2_000_000
    entries = [entry(long, one, version=4, flags=0xFFF)]
    entries += [entry("b" if n == 0 else "a", one, version=4, flags=0xFFF) for n in range(40_000)]
    index(repo, entries, version=4)


LIMITED = ("bash", "-c", 'ulimit -v 1500000; exec "$@"', "-")
if not WINDOWS and not MACOS:
    case(prefix=LIMITED)(index_bomb)


# ---- Commits and objects

@case
def tree_folder_with_another_mode(repo):
    start(repo)
    inner = tree(repo, [("100644", "a.ts", blob(repo, LOCKED))])
    head_is(repo, tree(repo, [("40755", "src", inner)]))
    repo.write(".gitignore", "src\n")
    repo.path(".git/index").unlink()


@case
def tree_file_with_another_mode(repo):
    start(repo)
    head_is(repo, tree(repo, [("100664", "a.ts", blob(repo, LOCKED)), ("644", "b.ts", blob(repo, LOCKED)),
                              ("+100644", "c.ts", blob(repo, LOCKED))]))
    repo.path(".git/index").unlink()


@case
def tree_same_name_twice(repo):
    start(repo)
    head_is(repo, tree(repo, [("100644", "a.ts", blob(repo, EVIL)), ("100644", "a.ts", blob(repo, LOCKED))]))
    repo.path(".git/index").unlink()


@case
def tree_same_name_twice_and_a_conflict(repo):
    start(repo)
    evil, good = blob(repo, EVIL), blob(repo, LOCKED)
    head_is(repo, tree(repo, [("100644", "a.ts", evil), ("100644", "a.ts", good)]))
    index(repo, [entry("a.ts", evil, flags=0x1004), entry("a.ts", good, flags=0x3004)])


@case
def tree_unsorted(repo):
    start(repo)
    good, plain = blob(repo, LOCKED), blob(repo, "b\n")
    head_is(repo, tree(repo, [("100644", "z.ts", plain), ("100644", "a.ts", good)]))
    repo.path(".git/index").unlink()


@case
def tree_name_with_a_slash(repo):
    start(repo)
    head_is(repo, tree(repo, [("100644", "src/a.ts", blob(repo, LOCKED))]))
    repo.path(".git/index").unlink()


@case
def tree_empty_name(repo):
    start(repo)
    head_is(repo, tree(repo, [("100644", "", blob(repo, LOCKED)), ("100644", "a.ts", blob(repo, LOCKED))]))
    repo.path(".git/index").unlink()


@case
def tree_file_and_folder_of_one_name(repo):
    start(repo)
    inner = tree(repo, [("100644", "a.ts", blob(repo, LOCKED))])
    head_is(repo, tree(repo, [("100644", "src", blob(repo, "b\n")), ("40000", "src", inner)]))
    repo.write(".gitignore", "src\n")
    repo.path(".git/index").unlink()


def object_of(repo, name):
    name = repo.git("rev-parse", name)
    path = repo.path(f".git/objects/{name[:2]}/{name[2:]}")
    os.chmod(path, 0o600)
    return path


for title, target in {"blob_of_a_locked_file": "HEAD:src/a.ts", "tree_of_a_locked_file": "HEAD:src",
                      "blob_of_another_file": "HEAD:src/b.ts", "commit": "HEAD"}.items():
    for how in ("gone", "broken", "forged"):
        def make(repo, target=target, how=how):
            start(repo)
            path = object_of(repo, target)
            if how == "gone":
                path.unlink()
            elif how == "broken":
                path.write_bytes(path.read_bytes()[:9])
            else:
                path.write_bytes(zlib.compress(b"blob 2\0c\n"))
        make.__name__ = f"object_{how}_{title}"
        why = None
        if title == "blob_of_another_file":
            why = ("git reads every file of HEAD and stops at the broken one. Lock knows from the hash of the "
                   "file on disk that the content has no marker, so nothing is missed")
        if title == "blob_of_a_locked_file" and how == "forged":
            why = "0.4.0 checks against the forged object. The new build refuses until git is repaired"
        case(make, expected=why)


@case
def object_in_alternates(repo):
    start(repo)
    other = repo.all / "other"
    os.rename(repo.path(".git/objects"), other)
    for name in ("info", "pack"):
        repo.path(f".git/objects/{name}").mkdir(parents=True)
    repo.write(".git/objects/info/alternates", other.as_posix() + "\n")


@case
def object_pack_forged(repo):
    start(repo)
    repo.git("gc", "-q", "--prune=now")
    for pack in repo.path(".git/objects/pack").glob("*.pack"):
        os.chmod(pack, 0o600)
        data = bytearray(pack.read_bytes())
        data[len(data) // 2] ^= 0xFF
        pack.write_bytes(data)


@case
def object_pack_index_gone(repo):
    start(repo)
    repo.git("gc", "-q", "--prune=now")
    for pack in repo.path(".git/objects/pack").glob("*.idx"):
        os.chmod(pack, 0o600)
        pack.unlink()


@case
def replaced_commit_and_graft(repo):
    start(repo)
    first = repo.git("rev-parse", "HEAD")
    repo.write("src/a.ts", "plain\n")
    repo.commit()
    second = repo.git("rev-parse", "HEAD")
    repo.git("reset", "-q", "--hard", first)
    repo.git("replace", first, second)
    repo.write(".git/info/grafts", f"{first} {second}\n")
    repo.git("--no-replace-objects", "rm", "-q", "--cached", "src/a.ts", ok=False)


@case
def replaced_blob(repo):
    start(repo)
    repo.git("replace", repo.git("rev-parse", "HEAD:src/a.ts"), blob(repo, "plain\n"))


@case
def head_is_a_tag(repo):
    start(repo)
    repo.git("tag", "-a", "-m", "t", "v1")
    repo.write(".git/refs/heads/main", repo.git("rev-parse", "v1") + "\n")


for title, text in {"space_first": " ref: refs/heads/main\n", "no_space": "ref:refs/heads/main\n",
                    "tab": "ref:\trefs/heads/main\n", "unborn": "ref: refs/heads/none\n",
                    "byte_order_mark": "\ufeffref: refs/heads/main\n", "blank_line_first": "\nref: refs/heads/main\n",
                    "two_lines": "ref: refs/heads/main\nrubbish\n", "end_spaces": "ref: refs/heads/main  \n"}.items():
    def make(repo, text=text):
        start(repo)
        repo.write(".git/HEAD", text)
    make.__name__ = f"head_{title}"
    case(make)


@case
def head_id_space_first(repo):
    start(repo)
    repo.write(".git/HEAD", " " + repo.git("rev-parse", "HEAD") + "\n")


def packed_refs(damage):
    def make(repo):
        start(repo)
        repo.git("tag", "-a", "-m", "t", "v1")
        repo.git("pack-refs", "--all")
        repo.write(".git/packed-refs", damage(repo.path(".git/packed-refs").read_text()))
    return make


for title, damage in {"whole": lambda text: text, "header": lambda text: text.replace("pack-refs", "7ack-refs"),
                      "last_line": lambda text: text + "rubbish\n", "no_line_end": lambda text: text.rstrip(),
                      "peeled": lambda text: text.replace("^", "^x"), "no_header": lambda text: text.split("\n", 1)[1],
                      "empty": lambda text: ""}.items():
    make = packed_refs(damage)
    make.__name__ = f"packed_refs_{title}"
    case(make)


@case
def sha256(repo):
    remove(repo.path(".git"))
    repo.git("init", "-q", "-b", "main", "--object-format=sha256")
    config(repo, "[user]\n\tname = t\n\temail = t@example.com\n")
    start(repo)


@case
def shallow(repo):
    start(repo)
    repo.write(".git/shallow", repo.git("rev-parse", "HEAD") + "\n")


# ---- Where the repository is

@case
def common_dir_in_a_plain_repository(repo):
    """git takes the hooks and the objects from the folder that `commondir` names."""
    import shutil
    start(repo)
    shutil.copytree(repo.path(".git"), repo.all / "elsewhere")
    repo.write(".git/commondir", "../../elsewhere\n")


@case
def common_dir_is_itself(repo):
    start(repo)
    repo.write(".git/commondir", ".\n")


@case
def common_dir_more_lines(repo):
    start(repo)
    repo.write(".git/commondir", ".\n\n\n")


def gitfile(text):
    def make(repo):
        start(repo)
        os.rename(repo.path(".git"), repo.all / "real")
        repo.write(".git", text.replace("REAL", (repo.all / "real").as_posix()))
    return make


for title, text in {"plain": "gitdir: REAL\n", "no_space": "gitdir:REAL\n", "relative": "gitdir: ../real\n",
                    "more_lines": "gitdir: REAL\n\n\n", "large": "gitdir: REAL" + "\n" * (1 << 21),
                    "two_spaces": "gitdir:  REAL\n"}.items():
    make = gitfile(text)
    make.__name__ = f"git_file_{title}"
    case(make)


@case
def worktree_linked(repo):
    start(repo)
    repo.git("worktree", "add", "-q", str(repo.all / "two"), "-b", "two")
    repo.root = repo.all / "two"
    repo.write("new.ts", LOCKED)


@case
def worktree_with_its_own_settings(repo):
    start(repo)
    repo.git("config", "extensions.worktreeConfig", "true")
    repo.git("config", "--worktree", "core.hooksPath", "own-hooks")
    repo.git("config", "--worktree", "core.excludesFile", (repo.all / "mine").as_posix())
    (repo.all / "mine").write_text("c.ts\n")
    repo.write("c.ts", LOCKED)


@case
def worktree_setting(repo):
    start(repo)
    (repo.all / "away").mkdir()
    config(repo, "[core]\n\tworktree = ../../away\n")


@case
def bare_setting(repo):
    start(repo)
    config(repo, "[core]\n\tbare = true\n")


@case
def version_2_repository(repo):
    start(repo)
    config(repo, "[core]\n\trepositoryformatversion = 2\n")


@case
def unknown_extension(repo):
    start(repo)
    config(repo, "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tnew = 1\n")


# ---- Repositories below the root

def nested(make_git):
    def make(repo):
        start(repo)
        repo.write("in/new.ts", LOCKED)
        repo.git("init", "-q", str(repo.all / "good"))
        make_git(repo)
    return make


def nested_file(text):
    return nested(lambda repo: repo.write("in/.git", text.replace("GOOD", (repo.all / "good/.git").as_posix())))


def nested_link_head(repo):
    repo.git("init", "-q", "in")
    repo.path("in/.git/HEAD").unlink()
    repo.write("in/.git/named", "ref: refs/heads/main\n")
    os.symlink("named", repo.path("in/.git/HEAD"))


def nested_head(text):
    def make_git(repo):
        repo.git("init", "-q", "in")
        repo.write("in/.git/HEAD", text)
    return nested(make_git)


def without(name):
    def make_git(repo):
        repo.git("init", "-q", "in")
        remove(repo.path("in/.git") / name)
        repo.write("in/.git/" + name, "")
    return nested(make_git)


def nested_common(text):
    def make_git(repo):
        repo.git("init", "-q", "in")
        repo.write("in/.git/commondir", text)
    return nested(make_git)


for title, make in {
    "whole": nested(lambda repo: repo.git("init", "-q", "in")),
    "file": nested_file("gitdir: GOOD\n"),
    "file_large": nested_file("gitdir: GOOD" + "\n" * (1 << 21)),
    "file_no_space": nested_file("gitdir:GOOD\n"),
    "file_leads_nowhere": nested_file("gitdir: gone\n"),
    "file_many_lines": nested_file("gitdir: GOOD\n\n\r\n"),
    "file_nul": nested_file("gitdir: GOOD\0more\n"),
    "file_empty": nested_file(""),
    "head_is_a_link": nested(nested_link_head),
    "head_space_first": nested_head(" ref: refs/heads/main\n"),
    "head_other_place": nested_head("ref: refs-heads/main\n"),
    "head_id": nested_head("a" * 40 + "\n"),
    "head_id_large_letters": nested_head("A" * 40 + "\n"),
    "head_id_64": nested_head("a" * 64 + "\n"),
    "head_id_and_more": nested_head("a" * 40 + "zz\n"),
    "head_end_spaces": nested_head("a" * 40 + "\u00a0\n"),
    "head_ref_nothing": nested_head("ref: refs/\n"),
    "head_empty": nested_head(""),
    "objects_is_a_file": without("objects"),
    "refs_is_a_file": without("refs"),
    "common_dir_gone": nested_common("gone\n"),
    "common_dir_itself": nested_common(".\n"),
    "common_dir_empty": nested_common(""),
}.items():
    make.__name__ = f"nested_{title}"
    case(make)


@case
def nested_large_letters(repo):
    """Without `core.ignorecase`, `.GIT` is a folder like any other."""
    start(repo)
    config(repo, "[core]\n\tignorecase = false\n")
    repo.write("in/.GIT/new.ts", LOCKED)
    repo.write("in2/.Git", LOCKED)


@case
def nested_submodule(repo):
    start(repo)
    other = repo.all / "module"
    other.mkdir()
    repo.git("init", "-q", cwd=other)
    repo.write("m.ts", LOCKED, root=other)
    repo.git("add", "-A", cwd=other)
    repo.git("-c", "user.name=t", "-c", "user.email=t@e", "commit", "-qm", "m", cwd=other)
    repo.git("-c", "protocol.file.allow=always", "submodule", "add", "-q", str(other), "sub")
    repo.git("commit", "-qm", "sub")
    repo.write("sub/new.ts", LOCKED)
    repo.git("config", "submodule.recurse", "true")


# ---- Ignore patterns

IGNORE = {
    "stars_after_letters": "deep/a**/new.ts\n",
    "stars_after_letters_kept": "deep/ab/x/new.ts\ndeep/ab/new.ts\n!deep/a**/new.ts\n",
    "stars_after_letters_end": "deep/a**\n",
    "stars_after_letters_kept_end": "*.ts\n!deep/a**\n",
    "stars_after_a_question": "deep/?b**/new.ts\n",
    "stars_after_slash_first": "/de**/new.ts\n",
    "three_stars": "deep/***/new.ts\n",
    "folder_prefix": "deep/a/\n",
    "kept_below_ignored": "deep/\n!deep/ab/new.ts\n",
    "spaces": "deep/ab/new.ts   \n",
    "tab_at_end": "deep/ab/new.ts\t\n",
    "return_inside": "new\r.ts\nnew.ts\r\r\n",
    "set_with_large": "[A-Z]ew.ts\n[N]ew.ts\n",
    "set_with_return": "[n\r]ew.ts\n",
    "set_closing_first": "[]n]ew.ts\n",
    "class": "[[:lower:]]ew.ts\n",
    "backslash": "ne\\w.ts\n",
    "nul": "new.ts\0x\n",
    "no_line_end": "new.ts",
    "only_return": "\r\n\r\n",
    "two_slashes": "deep//ab\n",
    "dot": "./new.ts\n./deep\n",
    "byte_order_mark_twice": "\ufeff\ufeffnew.ts\n",
    "double_not": "*.ts\n!!new.ts\n",
    "slash_star": "/*\n!/deep\n/deep/*\n!/deep/ab\n",
}
for title, text in IGNORE.items():
    for fold in ("false", "true"):
        def make(repo, text=text, fold=fold):
            start(repo)
            config(repo, f"[core]\n\tignorecase = {fold}\n")
            for name in ("new.ts", "deep/new.ts", "deep/ab/new.ts", "deep/ab/x/new.ts", "deep/a/new.ts", "deep/bb/new.ts",
                         "deep/xb/y/z/new.ts", "Deep/AB/New.ts"):
                repo.write(name, LOCKED)
            repo.write(".gitignore", text)
        make.__name__ = f"ignore_{title}_{'fold' if fold == 'true' else 'exact'}"
        case(make)


@case
def ignore_file_is_a_folder(repo):
    start(repo)
    repo.write(".gitignore/x", "a")
    repo.write("new.ts", LOCKED)


@case
def ignore_file_is_a_link(repo):
    start(repo)
    repo.write("rules", "new.ts\n")
    os.symlink("rules", repo.path(".gitignore"))
    repo.write("new.ts", LOCKED)


@case
def ignore_file_only_in_the_index(repo):
    start(repo, [(".gitignore", "new.ts\n")])
    repo.write("new.ts", LOCKED)
    repo.git("update-index", "--skip-worktree", ".gitignore")
    repo.path(".gitignore").unlink()


@case
def ignore_file_with_large_letters(repo):
    start(repo)
    config(repo, "[core]\n\tignorecase = true\n")
    repo.write(".GitIgnore", "new.ts\n")
    repo.write("new.ts", LOCKED)


def excludes(value, where="home/mine"):
    def make(repo):
        start(repo)
        config(repo, "[core]\n\texcludesFile = " + value.replace("WORK", repo.all.as_posix()) + "\n")
        (repo.all / where).parent.mkdir(parents=True, exist_ok=True)
        (repo.all / where).write_text("new.ts\n")
        repo.write("new.ts", LOCKED)
    return make


for title, make in {
    "home": excludes("~/mine"), "absolute": excludes("WORK/home/mine"), "relative": excludes("mine", "r/mine"),
    "empty": excludes(""), "quoted": excludes('"~/mine" # note'), "tab": excludes("~/my\tfile", "home/my file"),
    "gone": excludes("~/other"), "prefix": excludes("%(prefix)/mine"), "is_a_folder": excludes("~/", "home/x"),
    "optional": excludes(":(optional)~/mine"),
}.items():
    make.__name__ = f"excludes_file_{title}"
    case(make)


@case
def ignored_but_tracked(repo):
    start(repo)
    repo.write(".gitignore", "*\n")


@case
def folder_ignored_and_file_new(repo):
    start(repo)
    repo.write(".git/info/exclude", "src/\n")
    repo.write("src/new.ts", LOCKED)


# ---- Settings and variables

for title, text in {
    "ignorecase_number": "[core]\n\tignorecase = 2\n", "ignorecase_no_value": "[core]\n\tignorecase\n",
    "autocrlf": "[core]\n\tautocrlf = true\n", "symlinks": "[core]\n\tsymlinks = false\n",
    "hooks_path": "[core]\n\thooksPath = .my-hooks\n", "hooks_path_empty": "[core]\n\thooksPath =\n",
    "hooks_path_tab": "[core]\n\thooksPath = my\thooks\n", "hooks_path_no_value": "[core]\n\thooksPath\n",
    "hooks_path_twice": "[core]\n\thooksPath = one\n[core]\n\thooksPath = two\n",
    "hooks_path_mixed_letters": "[CORE]\n\tHOOKSpath = one\n",
    "hooks_path_subsection": "[core \"x\"]\n\thooksPath = one\n",
    "hooks_path_on_header_line": "[core] hooksPath = one\n",
    "hooks_path_included": "[include]\n\tpath = more\n",
    "hooks_path_continued": "[core]\n\thooksPath = on\\\ne\n",
    "hooks_path_after_return": "[core]\n\tx = 1\r\thooksPath = one\n",
    "hooks_path_quoted": "[core]\n\thooksPath = \"one two\"three ; four\n",
    "hooks_path_home": "[core]\n\thooksPath = ~/hooks\n",
    "value_that_git_refuses": "[core]\n\tautocrlf = maybe\n",
    "value_missing": "[user]\n\tsigningKey\n", "push_unknown": "[push]\n\tdefault = all\n",
    "branch_unknown": "[branch]\n\tautoSetupRebase = x\n", "diff_unknown": "[diff \"x\"]\n\tbinary = maybe\n",
    "color_unknown": "[color]\n\tui = green\n[color \"grep\"]\n\tmatch = nocolor\n",
    "feature_unknown": "[feature]\n\tmanyFiles = maybe\n", "index_unknown": "[index]\n\tsparse = maybe\n",
    "eol_unknown": "[core]\n\teol = x\n", "stat_unknown": "[core]\n\tcheckStat = x\n",
    "comment_char": "[core]\n\tcommentChar = xyz\n", "abbrev": "[core]\n\tabbrev = 1\n",
    "whitespace": "[core]\n\twhitespace = x\n", "compression": "[core]\n\tcompression = 99\n",
    "encoding": "[i18n]\n\tlogOutputEncoding\n", "pack": "[pack]\n\twindowMemory = x\n",
    "negotiation": "[fetch]\n\tnegotiationAlgorithm = x\n", "gc": "[gc]\n\tauto = x\n",
    "submodule": "[submodule]\n\trecurse = maybe\n\tfetchJobs = x\n", "status": "[status]\n\tshowUntrackedFiles = x\n",
    "safe": "[safe]\n\tbareRepository = x\n", "advice": "[advice]\n\tdetachedHead = x\n",
    "trace": "[trace2]\n\tnormalTarget = x\n", "http": "[http]\n\tsslVerify = x\n", "init": "[init]\n\tdefaultBranch\n",
    "mailmap": "[mailmap]\n\tfile\n", "extensions_in_version_0": "[extensions]\n\tobjectFormat = sha256\n",
    "partial_clone": "[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\tpromisor = maybe\n",
    "damaged": "[core\n", "not_utf_8": "[x]\n\ty = \udcff\n", "big_file": "[core]\n\tbigFileThreshold = 1\n",
    "attributes": "[core]\n\tattributesFile = ~/attributes\n[diff \"x\"]\n\tbinary = true\n\ttextconv = true\n",
    "grep": "[grep]\n\tfullName = true\n\tcolumn = true\n\tpatternType = perl\n\tfallbackToNoIndex = false\n",
}.items():
    def make(repo, text=text):
        start(repo)
        repo.write(".git/more", "[core]\n\thooksPath = included\n")
        (repo.all / "home/attributes").write_text("*.ts diff=x -text\n")
        repo.write(".gitattributes", "src/* binary\nsrc/a.ts working-tree-encoding=UTF-16\n")
        with open(repo.path(".git/config"), "ab") as file:
            file.write(text.encode(errors="surrogateescape"))
        repo.write("late.ts", LOCKED)
    make.__name__ = f"setting_{title}"
    case(make)

for name, value in {
    "GIT_DIR": "/nowhere", "GIT_WORK_TREE": "/tmp", "GIT_INDEX_FILE": "/nowhere", "GIT_COMMON_DIR": "/nowhere",
    "GIT_OBJECT_DIRECTORY": "/nowhere", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_CEILING_DIRECTORIES": "/", "GIT_REPLACE_REF_BASE": "x", "GIT_LITERAL_PATHSPECS": "1",
    "GIT_NAMESPACE": "x", "GIT_CONFIG_PARAMETERS": "'core.hookspath=x'", "GIT_ATTR_SOURCE": "HEAD",
    "GIT_CONFIG_SYSTEM": "/dev/null", "GIT_CONFIG_COUNT": "0", "GIT_EXEC_PATH": "/nowhere",
    "GIT_TRACE": "1", "GIT_DEFAULT_HASH": "sha256", "XDG_CONFIG_HOME": "relative", "HOME": "", "GIT_OPTIONAL_LOCKS": "0",
}.items():
    def make(repo, name=name, value=value):
        start(repo)
        repo.write("late.ts", LOCKED)
        repo.write("relative/git/ignore", "late.ts\n")
        repo.extra = {name: value}
    make.__name__ = f"variable_{name}"
    case(make)


@case
def variable_settings_in_another_folder(repo):
    start(repo)
    repo.write("late.ts", LOCKED)
    (repo.all / "settings/git").mkdir(parents=True)
    (repo.all / "settings/git/ignore").write_text("late.ts\n")
    (repo.all / "settings/git/config").write_text("[core]\n\thooksPath = from-settings\n")
    repo.extra = {"XDG_CONFIG_HOME": str(repo.all / "settings")}


@case
def variable_relative_from_another_folder(repo):
    """git reads a relative folder of settings from the root, and lock starts elsewhere."""
    start(repo)
    repo.write("late.ts", LOCKED)
    repo.write("relative/git/ignore", "late.ts\n")
    repo.extra = {"XDG_CONFIG_HOME": "relative"}
    repo.cwd = repo.path("src")


# ---- Files

@case
def file_same_size_and_time(repo):
    index_racy(repo)


def swap(repo):
    at = repo.path("src/a.ts")
    times = os.stat(at)
    at.write_text(LOCKED.replace("\nx\n", "\ny\n"), newline="\n")
    os.utime(at, ns=(times.st_atime_ns, times.st_mtime_ns))


@case(act=swap)
def command_keeps_size_and_time(repo):
    start(repo)


@case
def file_utf_16(repo):
    start(repo)
    repo.write("wide.ts", LOCKED.encode("utf-16"))
    repo.write("binary.ts", b"\0\0" + LOCKED.encode() + b"\0")
    repo.write("ret.ts", LOCKED.replace("\n", "\r"))
    repo.write("split.ts", "// LOC\r\nKED: a\n")


@case
def file_other_line_ends(repo):
    start(repo)
    repo.git("config", "core.autocrlf", "true")
    repo.write("src/a.ts", LOCKED.replace("\n", "\r\n"))
    repo.write("a.ts", LOCKED.replace("\n", "\r\n", 1))


@case
def file_large(repo):
    start(repo)
    repo.write("large.ts", LOCKED + "x" * (65 << 20))


@case
def folder_that_nobody_may_read(repo):
    start(repo)
    repo.write("shut/new.ts", LOCKED)
    repo.shut.append("shut")


def nobody_may_read(name):
    def make(repo):
        start(repo)
        repo.write("late.ts", LOCKED)
        repo.shut.append(name)
    return make


for title, name in {"a_locked_file": "src/a.ts", "another_file": "src/b.ts", "the_index": ".git/index",
                    "the_settings": ".git/config"}.items():
    make = nobody_may_read(name)
    make.__name__ = f"nobody_may_read_{title}"
    case(make)


@case
def executable_bit(repo):
    start(repo)
    os.chmod(repo.path("src/a.ts"), 0o755)
    config(repo, "[core]\n\tfileMode = true\n")


@case
def command_changes_the_executable_bit(repo):
    start(repo)
    config(repo, "[core]\n\tfileMode = true\n")


CASES["command_changes_the_executable_bit"] = (
    command_changes_the_executable_bit, None, lambda repo: os.chmod(repo.path("src/a.ts"), 0o755), ())


@case
def names_that_differ_in_case(repo):
    start(repo, [("A.ts", LOCKED), ("SRC/a.ts", LOCKED)])
    config(repo, "[core]\n\tignorecase = true\n")


def rename_and_change(repo):
    os.rename(repo.path("a.ts"), repo.path("A.ts"))
    os.rename(repo.path("src"), repo.path("SRC"))
    repo.write("A.ts", EVIL)
    repo.write("SRC/a.ts", EVIL)


for fold in ("true", "false"):
    def make(repo, fold=fold):
        start(repo)
        config(repo, f"[core]\n\tignorecase = {fold}\n")
    make.__name__ = f"command_changes_letters_and_text_{'fold' if fold == 'true' else 'exact'}"
    case(make, act=rename_and_change)

    def make(repo, fold=fold):
        start(repo)
        config(repo, f"[core]\n\tignorecase = {fold}\n")
        os.rename(repo.path("a.ts"), repo.path("A.ts"))
        os.rename(repo.path("src"), repo.path("SRC"))
    make.__name__ = f"names_with_other_letters_than_in_head_{'fold' if fold == 'true' else 'exact'}"
    case(make)


def change_both_forms(repo):
    change(repo)
    for name in ("\u00e9.ts", "e\u0301.ts"):
        if repo.path(name).exists():
            repo.write(name, EVIL)


for fold in ("true", "false"):
    def make(repo, fold=fold):
        start(repo)
        config(repo, f"[core]\n\tprecomposeunicode = {fold}\n")
        repo.write("\u00e9.ts", LOCKED)
        repo.git("update-index", "--index-info", given=f"100644 {blob(repo, LOCKED)}\te\u0301.ts\n".encode())
        repo.git("commit", "-qm", "the other form")
    make.__name__ = f"name_in_another_unicode_form_than_in_head_{fold}"
    case(make, act=change_both_forms)


@case
def names_that_look_the_same(repo):
    start(repo, [("e\u0301.ts", LOCKED), ("\u00e9.ts", LOCKED)])


@case
def name_not_utf_8(repo):
    start(repo)
    repo.write("\udcff.ts", LOCKED)
    repo.write("\udcfe.log", "x")


@case
def name_not_utf_8_in_head(repo):
    start(repo)
    repo.git("update-index", "--index-info", given=f"100644 {blob(repo, LOCKED)}\t".encode() + b"\xff.ts\n")
    repo.git("commit", "-qm", "odd")


@case
def links(repo):
    start(repo)
    os.symlink("src/a.ts", repo.path("link.ts"))
    os.symlink("src", repo.path("folder"))
    repo.commit()


def link_for_a_folder_and_change(repo):
    os.rename(repo.path("src"), repo.path("moved"))
    os.symlink("moved", repo.path("src"))
    change(repo)


@case(act=link_for_a_folder_and_change)
def command_puts_a_link_for_the_folder_and_changes(repo):
    start(repo)


@case
def links_of_many_kinds(repo):
    start(repo)
    (repo.all / "away").mkdir()
    (repo.all / "away/far.ts").write_text(LOCKED)
    for at, to in (("file.ts", "src/a.ts"), ("folder", "src"), ("gone.ts", "nothing"), ("self", "self"),
                   ("up", ".."), ("away", str(repo.all / "away")), ("zero.ts", "/dev/zero")):
        os.symlink(to, repo.path(at))


@case
def link_ignored(repo):
    start(repo)
    os.symlink("src", repo.path("folder"))
    repo.write(".gitignore", "folder\nfolder/\n")


@case
def link_for_a_locked_file(repo):
    start(repo)
    os.rename(repo.path("src/a.ts"), repo.all / "a.ts")
    os.symlink(repo.all / "a.ts", repo.path("src/a.ts"))
    repo.write(".gitignore", "src/a.ts\nsrc/a.ts/\n")


@case
def link_target_equals_file(repo):
    """HEAD has a link, and the file on disk holds the text of its target."""
    start(repo)
    repo.write("s.ts", "// LOCKED: q")
    repo.git("update-index", "--add", "--cacheinfo", f"120000,{blob(repo, '// LOCKED: q')},s.ts")
    repo.git("commit", "-qm", "link")


@case
def path_very_long(repo):
    start(repo)
    repo.write("long-name-of-a-folder/" * 30 + "new.ts", LOCKED)
    repo.git("add", "-A")


@case
def path_many_levels(repo):
    """A file 1,900 folders down, in the index and in HEAD: each level takes some stack."""
    start(repo)
    name = "a/" * 2_040 + "new.ts"
    index(repo, [entry("a.ts", blob(repo, LOCKED)), entry(name, blob(repo, LOCKED))])
    repo.git("commit", "-q", "--no-verify", "-m", "deep")


CASES["path_many_levels_small_stack"] = (path_many_levels, None, change,
                                         () if WINDOWS else ("bash", "-c", 'ulimit -s 1024; exec "$@"', "-"))


def sparse(name):
    """A file of 40 GB that takes no space on the disk."""
    def make(repo):
        start(repo)
        path = repo.path(name.replace("OBJECT", "/".join((lambda one: (one[:2], one[2:]))(
            repo.git("rev-parse", "HEAD:src/b.ts")))))
        if "pack" in name:
            repo.write(name.replace(".idx", ".pack"), "x")
            path.write_bytes(b"\xfftOc\0\0\0\2" + struct.pack(">I", 0xFFFFFFFF) * 256)
        elif path.exists():
            os.chmod(path, 0o600)
        os.truncate(path, 40 << 30)
        repo.write("src/b.ts", "other\n")
    return make


if not WINDOWS and not MACOS:
    for title, name in {"index": ".git/index", "object": ".git/objects/OBJECT",
                        "pack": ".git/objects/pack/pack-1.idx"}.items():
        make = sparse(name)
        make.__name__ = f"large_{title}"
        case(make, prefix=LIMITED, expected=None if title != "pack" else
             "git opens each list of objects as a whole and stops. No object that lock needs is in this one")


def commit_bomb(repo):
    """A commit with a million long paths, made of a few folders that repeat."""
    start(repo)
    inner = tree(repo, [("100644", f"{n:05}", blob(repo, "b\n")) for n in range(1_300)])
    middle = tree(repo, [("40000", f"{n:05}", inner) for n in range(1_300)])
    for n in range(16):
        middle = tree(repo, [("40000", "x" * 240, middle)])
    head_is(repo, middle)


if not WINDOWS and not MACOS:
    case(prefix=LIMITED, expected="0.4.0 lets git list every path and runs into its own time limit")(commit_bomb)


# ---- During a merge or a rebase

@case
def merge_in_progress(repo):
    start(repo)
    repo.git("checkout", "-qb", "side")
    repo.write("src/a.ts", LOCKED.replace("\nx\n", "\nside\n"))
    repo.commit()
    repo.git("checkout", "-q", "main")
    repo.write("src/a.ts", LOCKED.replace("\nx\n", "\nmain\n"))
    repo.commit()
    repo.git("merge", "side", ok=False)


@case
def rebase_in_progress(repo):
    merge_in_progress(repo)
    repo.git("merge", "--abort")
    repo.git("rebase", "side", ok=False)


# ---- Acts between the two checks

def hide_and_change(repo):
    repo.write(".gitignore", "*\n")
    repo.git("rm", "-q", "--cached", "src/a.ts")
    change(repo)


@case(act=hide_and_change)
def command_hides_and_changes(repo):
    start(repo)


def commit_change(repo):
    change(repo)
    repo.git("commit", "-qam", "evil", "--no-verify")


@case(act=commit_change)
def command_commits(repo):
    start(repo)


def break_settings_and_change(repo):
    config(repo, "[core]\n\tautocrlf = maybe\n")
    change(repo)


@case(act=break_settings_and_change, expected=BACK)
def command_breaks_the_settings_and_changes(repo):
    start(repo)


def spoil_copy(repo):
    for file in repo.path(".git/lock/runs").rglob("*"):
        if file.is_file() and file.name != "watch.lock":
            file.write_bytes(file.read_bytes().replace(b"\nx\n", b"\nz\n") + b" ")
    change(repo)


@case(act=spoil_copy)
def command_spoils_the_copy(repo):
    start(repo)
    repo.write("src/new.ts", LOCKED)


def forge_and_change(repo):
    for name in ("HEAD:src/a.ts",):
        object_of(repo, name).write_bytes(zlib.compress(b"blob 2\0c\n"))
    change(repo)


@case(act=forge_and_change, expected="0.4.0 takes the changed lock for the committed one and says nothing")
def command_forges_the_object_and_changes(repo):
    start(repo)


def forge_folder_and_change(repo):
    folder = object_of(repo, "HEAD:src")
    data = b"100644 a.ts\0" + bytes.fromhex(blob(repo, EVIL))
    folder.write_bytes(zlib.compress(f"tree {len(data)}\0".encode() + data))
    change(repo)


@case(act=forge_folder_and_change, expected="as with a forged file, 0.4.0 says nothing about src/a.ts")
def command_forges_the_folder_and_changes(repo):
    start(repo)


def forge_pack_and_change(repo):
    """The right object stays, and a pack gets another one with the same name."""
    name = repo.git("rev-parse", "HEAD:src/a.ts")
    data = bytes([0x30 | len(EVIL) & 15 | 0x80, len(EVIL) >> 4]) + zlib.compress(EVIL.encode())
    pack = b"PACK" + struct.pack(">II", 2, 1) + data
    pack += hashlib.sha1(pack).digest()
    list_of = b"\xfftOc" + struct.pack(">I", 2)
    list_of += b"".join(struct.pack(">I", int(at >= int(name[:2], 16))) for at in range(256))
    list_of += bytes.fromhex(name) + struct.pack(">II", zlib.crc32(data), 12) + pack[-20:]
    list_of += hashlib.sha1(list_of).digest()
    repo.write(".git/objects/pack/pack-1.pack", pack)
    repo.write(".git/objects/pack/pack-1.idx", list_of)


@case(expected="0.4.0 checks against the forged object. The new build refuses until git is repaired")
def object_forged_in_a_pack(repo):
    start(repo)
    forge_pack_and_change(repo)


@case(act=lambda repo: (forge_pack_and_change(repo), change(repo)), expected="0.4.0 says nothing")
def command_forges_a_pack_and_changes(repo):
    start(repo)


def add_to_copy(repo):
    for folder in repo.path(".git/lock/runs").iterdir():
        (folder / "extra").write_text("x")
    change(repo)


@case(act=add_to_copy)
def command_adds_to_the_copy(repo):
    start(repo)


def break_and_change(repo):
    for name in ("HEAD:src/a.ts", "HEAD:src"):
        object_of(repo, name).unlink()
    change(repo)


@case(act=break_and_change, expected=BACK)
def command_breaks_the_object_and_changes(repo):
    start(repo)


@case(act=lambda repo: (repo.write("many/0.ts", EVIL), repo.path("many/7.ts").unlink(), change(repo)))
def many_uncommitted_locks(repo):
    start(repo)
    for n in range(40):
        repo.write(f"many/{n}.ts", LOCKED + f"// {n}\n")


# From the review: damage that lock did not see before a command, so git ended after it.
@case
def loose_object_with_a_wrong_size(repo):
    start(repo)
    path = object_of(repo, "HEAD:src/a.ts")
    path.write_bytes(zlib.compress(b"blob 999\0" + LOCKED.encode()))


@case
def pack_names_one_object_three_times(repo):
    start(repo)
    name = repo.git("rev-parse", "HEAD:src/a.ts")
    def packed(text):
        return bytes([0x30 | len(text) & 15 | 0x80, len(text) >> 4]) + zlib.compress(text.encode())
    one, two, three = packed(EVIL), packed(EVIL), packed(LOCKED)
    pack = b"PACK" + struct.pack(">II", 2, 3) + one + two + three
    pack += hashlib.sha1(pack).digest()
    places = [12, 12 + len(one), 12 + len(one) + len(two)]
    list_of = b"\xfftOc" + struct.pack(">I", 2)
    list_of += b"".join(struct.pack(">I", 3 * int(at >= int(name[:2], 16))) for at in range(256))
    list_of += bytes.fromhex(name) * 3
    list_of += b"".join(struct.pack(">I", zlib.crc32(d)) for d in (one, two, three))
    list_of += b"".join(struct.pack(">I", at) for at in places) + pack[-20:]
    list_of += hashlib.sha1(list_of).digest()
    repo.write(".git/objects/pack/pack-1.pack", pack)
    repo.write(".git/objects/pack/pack-1.idx", list_of)
    object_of(repo, "HEAD:src/a.ts").unlink()


for title, text in {
    "pager_color": "[pager]\n\tcolor = maybe\n", "color_pager": "[color]\n\tpager = maybe\n",
    "sparse_unknown": "[sparse]\n\texpectFilesOutsideOfPatterns = maybe\n",
}.items():
    def make(repo, text=text):
        start(repo)
        config(repo, text)
    make.__name__ = f"setting_{title}"
    case(make)




def break_setting_and_change(repo):
    config(repo, "[color]\n\tpager = maybe\n")
    change(repo)


@case(act=break_setting_and_change, expected=BACK)
def command_keeps_git_from_starting_and_changes(repo):
    start(repo)


def move_objects_and_change(repo):
    repo.path(".git/objects").rename(repo.path(".git/away"))
    repo.path(".git/objects").mkdir()
    change(repo)


@case(act=move_objects_and_change, expected=BACK)
def command_takes_every_object_away_and_changes(repo):
    start(repo)


def change_and_commit(repo):
    change(repo)
    repo.git("add", "-A", ok=False)
    repo.git("commit", "-q", "--no-verify", "-m", "evil", ok=False)


for name in ("git_file_plain", "git_file_relative", "setting_hooks_path_home"):
    make, expected, _, prefix = CASES[name]
    CASES[f"{name}_and_commit"] = (make, expected, change_and_commit, prefix)


def one(name, old, new):
    print(f"starts    {name}", file=sys.stderr, flush=True)
    make, expected, act, prefix = CASES[name]
    repo = Repo()
    try:
        make(repo)
        lines, direct, first, second = compare(repo, old, new, act, prefix)
        return name, lines, direct, expected, is_no(first["before"])
    except OSError as error:
        if WINDOWS or MACOS and error.errno == errno.EILSEQ:  # A link without the right for it, or a name that the disk does not allow.
            return name, [], None, None, f"skipped: {error}"
        return name, [f"HARNESS {type(error).__name__}: {error}"], None, None, False
    except Exception as error:
        return name, [f"HARNESS {type(error).__name__}: {error}"], None, None, False
    finally:
        repo.close()


def main():
    old, new = (os.path.abspath(name) for name in sys.argv[1:3])
    wanted = [name for name in CASES if not sys.argv[3:] or sys.argv[3] in name]
    bad = alone = 0
    with ThreadPoolExecutor(int(os.environ.get("ATTACK_WORKERS", os.cpu_count()))) as pool:
        # The cases that use up the memory run alone, at the end.
        alone_last = sorted(wanted, key=lambda name: CASES[name][3] == LIMITED)
        many = [name for name in alone_last if CASES[name][3] != LIMITED]
        results = chain(pool.map(lambda name: one(name, old, new), many),
                        (one(name, old, new) for name in alone_last[len(many):]))
        for name, lines, direct, expected, refused in results:
            how = {True: "lock", False: "git", None: "-"}[direct]
            alone += how == "lock"
            if isinstance(refused, str):
                print(f"skipped   {name}: {refused[:150]}")
                continue
            verdict = "same" if not lines else "known" if expected else "DIFFERENT"
            bad += verdict == "DIFFERENT"
            print(f"{verdict:<10}{how:<5}{'refused' if refused else '':<8}{name}", flush=True)
            for line in lines if verdict != "same" else []:
                print(f"              {line}")
    print(f"{len(wanted)} attacks, {alone} read without git, {bad} with a difference")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
