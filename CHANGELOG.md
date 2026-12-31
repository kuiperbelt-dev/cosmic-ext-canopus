# Canopus changelog

## 0.2.1 (2026-12-31)

- The large sign on the Overview draws its green check when a backup finishes.

## 0.2.0 (2026-12-30)

- What changed: the files that were added, changed or deleted between two backups, largest first.
- Delete this backup…, on past backups, for when something very large or private got into one.
- A copied recovery key can be pasted for 20 seconds after the first paste, then it is gone, also while Canopus is
  in the background. Clipboard managers that keep everything they see no longer get it.
- Turn on, Copy this computer’s key and Start new backups instead are buttons.
- Buttons and spacing follow the density set in COSMIC.
- Installed programs are backed up whole: the node_modules folders inside them are no longer left out.
- Past backups open quickly, also after old backups were removed from a place with millions of files.
- Problems, and each finished backup and cleanup, are written to the system log.

## 0.1.0 (2026-12-29)

The first version. Canopus makes and restores backups with BorgBackup on the COSMIC desktop.

- Back up folders on a schedule to a USB disk, a server or a folder, encrypted with a recovery key.
- The Overview and an optional panel applet show the last and next backup, what was new, and what is wrong.
- Old backups are removed by clear rules, the backups are checked, and a restore is tested every week.
- See folders as they were in each backup, also as cards going back in time (3D history), and search all backups.
- Restore files and folders, with Undo until the next restore.
- Open a backup in your file manager, or right-click a file in Files and choose "Past versions".
- Get your files and app settings from a backup of another computer, and see which apps it had installed.
- Switch from Vorta and go back to it, or open backups that were made before.
- Works on Pop!_OS and Ubuntu 24.04 and later, and on Debian 13. On 24.04 the package brings the BorgBackup it needs.
