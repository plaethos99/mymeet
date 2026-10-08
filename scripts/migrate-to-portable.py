"""Move an existing MyMeeting install's data into a portable folder.

    python scripts/migrate-to-portable.py <portable folder>

Moves (not copies) everything MyMeeting stored outside the portable folder:
  %APPDATA%\\com.mymeeting.app      -> data\\  (database, settings, models, summaries)
  %LOCALAPPDATA%\\com.mymeeting.app -> data\\webview\\  (screen storage)
  %APPDATA%\\mymeeting              -> data\\  (notification settings)
  Music\\meetily-recordings, Music\\mymeeting-recordings -> data\\recordings\\
and rewrites each meeting's recording folder in the database. MyMeeting must
not be running. Existing files in the portable folder are never overwritten.
"""
import os
import shutil
import sqlite3
import sys
from pathlib import Path

portable = Path(sys.argv[1]).resolve()
data = portable / "data"
data.mkdir(parents=True, exist_ok=True)

home = Path(os.environ["USERPROFILE"])
roaming = Path(os.environ["APPDATA"])
local = Path(os.environ["LOCALAPPDATA"])


def move_contents(src: Path, dst: Path) -> None:
    if not src.is_dir():
        return
    dst.mkdir(parents=True, exist_ok=True)
    for item in src.iterdir():
        target = dst / item.name
        if target.exists():
            if item.is_dir() and target.is_dir():
                move_contents(item, target)
                continue
            print(f"  kept existing {target} (left {item})")
            continue
        shutil.move(str(item), str(target))
        print(f"  moved {item} -> {target}")
    try:
        src.rmdir()
        print(f"  removed empty {src}")
    except OSError:
        print(f"  {src} not empty, left in place")


print("App data:")
move_contents(roaming / "com.mymeeting.app", data)
print("Screen storage:")
move_contents(local / "com.mymeeting.app", data / "webview")
print("Notification settings:")
move_contents(roaming / "mymeeting", data)

print("Recordings:")
recordings = data / "recordings"
old_roots = [home / "Music" / "meetily-recordings", home / "Music" / "mymeeting-recordings"]
db_path = data / "meeting_minutes.sqlite"
db = sqlite3.connect(db_path) if db_path.exists() else None
for old_root in old_roots:
    if not old_root.is_dir():
        continue
    # Don't move Windows' desktop.ini or other stray files, only meeting folders.
    for folder in [p for p in old_root.iterdir() if p.is_dir()]:
        target = recordings / folder.name
        if target.exists():
            print(f"  kept existing {target}")
            continue
        recordings.mkdir(parents=True, exist_ok=True)
        shutil.move(str(folder), str(target))
        print(f"  moved {folder} -> {target}")
        if db:
            n = db.execute(
                "UPDATE meetings SET folder_path = ? WHERE folder_path = ?",
                (str(target), str(folder)),
            ).rowcount
            print(f"    database: {n} meeting(s) now point to the new folder")
    try:
        leftovers = [p for p in old_root.iterdir() if p.name.lower() != "desktop.ini"]
        if not leftovers:
            shutil.rmtree(old_root)
            print(f"  removed empty {old_root}")
    except OSError as e:
        print(f"  could not remove {old_root}: {e}")
if db:
    db.commit()
    missing = [r for r in db.execute("SELECT title, folder_path FROM meetings")
               if r[1] and not str(r[1]).startswith(str(data))]
    for title, path in missing:
        print(f"  note: '{title}' still points outside the portable folder: {path}")
    db.close()
print("Done.")
