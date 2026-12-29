#!/usr/bin/env python3
"""A throwaway repository with many backups of a made-up garden folder, for trying the 3D history.

    tools/past.py NEW-FOLDER BACKUPS

Below NEW-FOLDER: repo/ (not encrypted), live/ (the files now), home/ (HOME and borg's folders). Most backups change
something in home/ada/Garden, some nothing. The newest is from March 10, 2027, 14:00 UTC, the others 8 hours apart.
"""

import datetime
import os
import random
import subprocess
import sys
import time

NEWEST = datetime.datetime(2027, 3, 10, 14, tzinfo=datetime.timezone.utc)
NAMES = [
    "Bed layout.svg", "Bulb order.ods", "Compost notes.md", "Fence quote.pdf", "Frost dates.csv", "Garden plan.md",
    "Greenhouse.md", "Rain barrel.jpg", "Rose pruning.md", "Seed order 2027.ods", "Soil test results.pdf",
    "Tool list.txt", "Tomato trial.csv", "Watering schedule.pdf",
]


def main():
    if len(sys.argv) != 3 or os.path.exists(sys.argv[1]):
        sys.exit(__doc__)
    top, count = os.path.abspath(sys.argv[1]), int(sys.argv[2])
    live, home, repo = (os.path.join(top, d) for d in ("live", "home", "repo"))
    garden = os.path.join(live, "home/ada/Garden")
    for d in ("Photos", "Plans from last year"):
        os.makedirs(os.path.join(garden, d))
    os.makedirs(home)
    env = {
        "PATH": os.environ["PATH"], "HOME": home, "BORG_BASE_DIR": os.path.join(home, "borg"), "LANG": "C.UTF-8",
        "TZ": "UTC", "BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK": "yes",
    }

    def borg(*args):
        subprocess.run(["borg", *args], cwd=live, env=env, check=True)

    chance = random.Random(7)

    def write(name, when):
        path = os.path.join(garden, name)
        with open(path, "wb") as f:
            f.write(chance.randbytes(chance.randint(400, 90_000)))
        os.utime(path, (when, when))

    first = NEWEST - datetime.timedelta(hours=8 * (count - 1))
    borg("init", "--encryption", "none", repo)
    for name in NAMES[::2]:
        write(name, first.timestamp() - 86400 * chance.randint(2, 90))
    write("Photos/Beds in fall.jpg", first.timestamp() - 86400)
    write("Plans from last year/Garden plan 2026.md", first.timestamp() - 86400 * 40)
    for n in range(count):
        when = first + datetime.timedelta(hours=8 * n)
        if chance.random() < 0.8:
            for name in chance.sample(NAMES, chance.choice([1, 1, 1, 2, 3])):
                path = os.path.join(garden, name)
                if os.path.exists(path) and chance.random() < 0.15:
                    os.remove(path)
                else:
                    write(name, when.timestamp() - chance.randint(600, 25_000))
        borg("create", "--timestamp", when.strftime("%Y-%m-%dT%H:%M:%S"), f"{repo}::desk-{when:%Y-%m-%dT%H.%M}",
             "home/ada")
    print(f"{time.strftime('%H:%M:%S')} {count} backups in {repo}")


main()
