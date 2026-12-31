# Canopus manual

Canopus saves copies of your files on a disk, a server or a folder, by itself. Each backup keeps your folders as they
were at that time, so you can go back to them and get files out again. It is built on BorgBackup.

## Contents

- [Setting up](#setting-up)
- [The recovery key](#the-recovery-key)
- [What is backed up](#what-is-backed-up)
- [Overview](#overview)
- [Past backups](#past-backups)
- [Restore](#restore)
- [Past versions from Files](#past-versions-from-files)
- [Show in Files](#show-in-files)
- [Bring files from an old computer](#bring-files-from-an-old-computer)
- [Installed apps](#installed-apps)
- [Old backups](#old-backups)
- [Panel and notifications](#panel-and-notifications)
- [Coming from Vorta](#coming-from-vorta)
- [If the computer is lost](#if-the-computer-is-lost)
- [Known limits](#known-limits)
- [Keyboard reference](#keyboard-reference)

## Setting up

![The first page, with a USB disk, the network and a folder to choose from](images/first.png)

Choose where to keep the backups:

- **A USB disk.** Plug it in and it is listed by name, with the room left on it.
- **On the network…** for another computer or a network drive you can reach with SSH.
- **Another folder…** for any folder. If it is on the same disk as your files, you lose both when that disk fails.

In the place you choose, Canopus makes a folder of its own, named `Backups-` and the name of your computer.

### On the network

The server needs BorgBackup installed on it, version 1.2 or 1.4.

The easiest way is to connect to the server in Files first. It is then in the list at the left, and
**Choose in Files…** lets you pick the folder. Or type the address: the server, such as `anna@nas` or
`anna@nas:2222`, and the folder.

The first time, Canopus asks **Is this your server?** and shows the server's fingerprint. If the server does not let
this computer in yet, choose **Enter the password…**. You type the password once, and Canopus adds a key of its own
to the server, for that folder only. **Copy this computer's key** is for servers where you add keys yourself.

### The last page

![The last page of setting up](images/setup.png)

It shows how much is in your home folder and where it goes. **Exclude…** leaves things out and **Change…** picks
another place. Under **Back up** choose every hour, every day, every week or only by hand.

Save the recovery key, then click **Start the first backup**. The first one takes longest. Later ones only send what
changed. You can close the window while it runs.

If the place already has backups, Canopus asks what to do with them: **Continue these backups**, or **Just look at
them**.

## The recovery key

Your backups are encrypted. The recovery key opens them: 32 letters and digits in groups of four.

This computer remembers it for you. You need it when this computer is gone, so keep it somewhere else:

- **Copy** it into a password manager, or anywhere you keep passwords. It leaves the clipboard 20 seconds after you paste it, or after a minute if you don't. If Canopus opened a password manager for you, you have five minutes.
  With a password manager installed, the button copies the key and opens it, and the key stays five minutes.
- **Save to a file…** on a USB stick or another disk. Canopus does not let you save it among the files it backs up.
- Or print that file and put it away.

Without the key nobody can open the backups, you included. Settings > **Recovery key** gives it to you again while
this computer works.

## What is backed up

Your home folder, unless you change it. The **Folders** page has:

- **Back up**: your home folder, and **Add a folder…** for folders outside it.
- **Exclude**: things that are not worth keeping, all switched on: temporary files of apps and browsers, the Trash,
  folders that programming tools can make again, and downloaded Flatpak apps and containers.
- **Also exclude**: **Add…** a folder, or a kind of file such as `*.iso`.

The rest of the system is not backed up. Of your apps, only a [list](#installed-apps) is kept.

## Overview

![Overview after a backup](images/overview.png)

The large line says whether this computer is backed up. **Your files are backed up** shows only when the last backup
is recent for the schedule:

- every hour: from the last day
- every day: from the last two days
- every week: from the last two weeks
- by hand: from the last week

Otherwise the line says what is wrong, or how old the last backup is. Under it are the last backup, the next one and
the place, with the room left there. **Back up now** starts a backup at once. **Stop** ends one that is running.

A backup waits, and the page says what for, while the disk is not plugged in, while the computer runs on battery or
while you are on a connection with a data limit. Switch **On connections with a data limit, such as a phone hotspot**
on in Settings if it should run there too.

Other backup programs that run by themselves are noticed: Vorta, Pika Backup, Déjà Dup and borgmatic. When one of
them writes to the same place, Canopus waits until you turn its schedule off.

## Past backups

![A folder in an earlier backup](images/past.png)

Each backup shows your folders as they were.

- Pick a time in the list on the right. **Now** is what is on the computer.
- **Earlier** and **Later** go to the next backup in which this folder was different.
- **Current version** compares each file with the one you have now: unchanged, changed or deleted. **New** marks files
  you made since.
- **Preview** (Space) shows what is in a file.
- **Search backups** (Ctrl+F) finds a file by name in all backups, also one you deleted.

### Delete one backup

For when something very large or private got into a backup. Right-click the backup in the list on the right, or pick it
and use the **…** button or Edit > **Delete this backup…**. Canopus says how many files are only in that backup.
Deleting can't be undone.

- A file is gone only when no backup has it. To get rid of a file everywhere, delete every backup that has it.
- The backup shows **Deleting…** until it is gone. You can close the window. With the disk or server away, it shows
  **Waiting to delete** and goes when they are back.
- While it waits, right-click it and pick **Do not delete it** to keep it.
- The newest backup stays until the next one is made. Backups that Canopus did not make can't be deleted, and none
  can while the backups are damaged.

### Versions of a file

![The versions of one file](images/versions.png)

Select a file and click **Versions** to see each time it changed, and what was in it then.
**Restore this version…** brings that one back.

### What changed

To see why a backup was large, right-click it in the list and choose **What changed…**. The **…** button and the View
menu have it too. It lists the files that were added, changed or deleted since the backup before, the largest first.

- **From** and **To** pick any two backups.
- **Everything** shows the whole backup instead of the folder you were in.
- Click a file to go to it.
- **To: Now** compares with this computer, for backups made here.

### 3D history

![The 3D history of a folder](images/history.png)

The button at the top right, or View > **3D history**, puts the backups of a folder behind each other. Go back and
forth with the arrow keys, the scroll wheel or the line of dates.

## Restore

![Restoring a file that exists already](images/restore.png)

Select files and folders and click **Restore…**. Choose where they go:

- **Original location**
- **Original location, as copies**, next to the ones you have
- **Another folder…**

For a file that exists already, choose **Keep both**, **Replace** or **Skip**. Replaced files are moved to the Trash.
**Undo** (Ctrl+Z) takes back the last restore.

## Past versions from Files

Right-click a file or folder in COSMIC Files and choose **Past versions**. Canopus opens with the versions of that
file. With several files picked, it opens the folder they are in.

The entry is added when you turn on backups. To take it out or put it back, open Settings (Ctrl+,) and use
**“Past versions” in the right-click menu of Files**.

## Show in Files

![A backup shown in Files](images/show-in-files.png)

**Show in Files** (Ctrl+E) opens the folder on screen, as it is in that backup, in the file manager. Open files there
and copy them out. Nothing in it can be changed.

- There is one folder per backup, named by date and time.
- Pictures have no thumbnails, and folders show no number of items.
- The folders go away after 15 minutes without use, when you log out and when the backup disk is removed.

It needs the package `fuse3`. When a file does not open, a notification says why:

| Notification | What to do |
|---|---|
| A backup is running | Open the file again when it has finished. |
| The disk is not connected | Connect the disk, then use **Show in Files** again. |
| The server does not answer | Check the network. |
| The server does not let this computer in | Check the SSH key for the server. |
| Open the backups in Canopus | Open them there, then use **Show in Files** again. |
| The saved recovery key does not open these backups | Open the backups again in Canopus. |
| The file is too large to open here. Use Restore in Canopus | Restore the file in Canopus. |

## Bring files from an old computer

![Choosing what to bring](images/bring.png)

For a new or reinstalled computer. On the first page, or in File > **Bring files from an old computer…**:

1. Pick the disk, server or folder with the old computer's backups, and enter its recovery key.
2. The newest backup is shown. **Another backup…** picks an earlier one.
3. Untick what you do not want. Your folders, loose files and app settings are ticked. Folders that were backed up
   from outside your home folder are not.
4. Click **Bring my files**.

Your old home folder becomes your home folder here, also under another user name.

- A different file that is here already is replaced, and the one from here goes to the Trash.
- A folder that is here already is never replaced by a file.
- If it stops, start it again. What is here already is not fetched again.
- If something did not come, the last page says what and why, and **Bring the rest** tries again.
- **Undo** takes all of it back.

Saved passwords, the Trash and the settings of Canopus are not brought. Enter your passwords again, and sign out
afterward so that your apps use their old settings.

## Installed apps

![The apps of a backup](images/apps.png)

View > **Installed apps…** lists the apps you had when the backup on screen was made. Those that are not on this
computer come first:

- **Get** opens a Flatpak app in the store.
- **Copy install command** copies one line for a terminal that installs the missing packages.

Canopus installs nothing by itself. The list holds Flatpak apps and packages you installed that have a menu entry,
not Snaps or AppImages.

## Old backups

So that the disk does not fill up, older backups are thinned out. Settings > **Keep** has:

- **Everything**: nothing is removed.
- **Standard**: hourly for 24 hours, daily for 30 days, weekly for a year, then monthly.
- **Less**: hourly for 24 hours, daily for 7 days, 4 weekly and 6 monthly.
- **Custom**: your own numbers.

Before anything is removed you see how many backups stay and how many go. The newest three always stay. Removal
runs once a day, after a good backup.

Canopus also checks its work: every week it restores a few files and compares them, and every month it checks the
backups for damage.

## Panel and notifications

Settings > **Show in the panel** puts an icon in the panel. It opens a small window with the last backup, the next
one, **Back up now** and **Browse past backups**.

A notification tells you when there has been no good backup for a while, when the backup disk has not been seen for
a week, when the backups are damaged and when a test restore fails.

## Coming from Vorta

Canopus finds the places Vorta backs up to and lists them on the first page under **Import from Vorta**. You can look
through your past backups while Vorta goes on making them.

To let Canopus take over, choose **Switch from Vorta…**. The folders, the rules for leaving things out and the
schedule come with it. Commands that Vorta runs before or after a backup do not. Then, in Vorta, set **Schedule** to
**Manual only**.

The backups Vorta made are never removed. To go back to Vorta, change **Backups made by** in Settings.

## If the computer is lost

You need the recovery key and the disk or server with the backups.

1. Install Canopus on another computer.
2. For everything at once, choose **Bring files from an old computer**.
3. To get only a few files, choose **Use earlier backups…**, then **Just look at them**, and restore what you need.

For a server, the new computer has to be let in again: you are asked for the server's password once.

## Known limits

- Backups run while you are signed in.
- It backs up to one place.
- A program's open database is saved as it is at that moment.

## Keyboard reference

| Key | Does |
|---|---|
| ↑, ↓ | Move |
| Enter | Open |
| Backspace, Alt+↑ | Parent folder, or back |
| Space | Preview |
| Ctrl+Space, Insert | Select or deselect |
| Ctrl+A | Select all |
| Alt+←, Alt+→ | Previous or next version of this folder |
| Ctrl+I | Versions |
| Ctrl+F | Search |
| Ctrl+R | Restore |
| Ctrl+Z | Undo restore |
| Ctrl+E | Show in Files |
| F5 | Refresh |
| Ctrl+H | Show hidden files |
| Ctrl+O | Open backups |
| Ctrl+, | Settings |
| Ctrl+? | Keyboard shortcuts |
| Ctrl+W | Close window |
| Ctrl+Q | Quit |

In the 3D history: ← and → go back and forth, Page Up and Page Down by five, Home and End to the newest and oldest.
