# Changelog

English | [简体中文](CHANGELOG.md)

The in-app update dialog shows the entries of the new version, so each one is written for users.

## 0.1.72

- Videos removed from the library no longer come back after a scan, and they keep their tags and favorites. Right-click one under the new "Removed" on the left to put it back
- Removing a folder now asks first and says how many videos lose their tags and favorites. Handling duplicates always leaves one of each group, shows its progress and can be cancelled
- A video that can't be opened is named, and the next one plays. Opening a large folder or a network drive no longer freezes the window, and screenshots and subtitles say so when they fail
- Playback progress is no longer lost when another window or a scan is using the database. It's kept and saved a little later
- Videos moved to another disk keep their dates, permissions and Finder tags. Copies left by an unexpected exit are cleaned up at the next start
- After an external display is unplugged, the window opens on a screen that's still there, and picture-in-picture stays on its own screen. The quick settings panel and the side lists scroll when the window is short
- In multi-view, the media keys on your keyboard or headset control the selected video. A new shuffled round no longer starts with the video that just played
- While the library is locked, the recycle bin in Settings asks for the password too. A failed update check is tried again at the next start, and a failed install can be retried right away

## 0.1.71

- New: parts you watch again and again. Once you've watched a part 3 times, a pink hill rises over it on the seek bar, higher the more you watch it. Press J for the next one and Shift+J for the previous one. Counting starts with this version, so earlier viewing isn't included
- This stays on your computer, and private mode neither records nor shows it. Turn it off in Settings → History, or clear it with "Clear play stats"

## 0.1.70

- The mouse wheel barely moved the playlist and the Marks tab. Both now scroll smoothly and keep up with the wheel
- Scrolling lists and moving the pointer are smoother during playback, as video frames no longer hold up the interface

## 0.1.69

- Favorite, folder and delete controls now stay beside the back button when playback details change
- The top bar prioritizes file size and average MB per minute as the window narrows. Click the ellipsis for full details and, in compact windows, the Multi-view and Several windows switches
- The top bar and playlist now share file size measurements that refresh in the background

## 0.1.68

- The playback top bar now shows average MB per minute next to the file size. It hides this value when space is limited or the file size or duration is unknown

## 0.1.67

- Fixed videos in the recycle bin that could not be restored, deleted or expired after an external disk was reconnected
- Fixed videos on FAT32 / exFAT disks that might not move to the recycle bin on Windows
- Recycle bin entries whose file was removed by hand can now be deleted. While a disk isn't connected, expired videos wait until the next start with it connected, without a lasting warning or hiding scan progress
- Fixed some videos losing their tags or being renamed to "name (2)" when restored
- If you switched videos or reordered the list before undoing a delete, the video goes back into the list with a message and playback isn't interrupted
- Videos dropped on "Play later" start right away when the current one has already ended
- In long playlists, rows you scroll to get their duration first. One unreadable file no longer keeps the rest of a folder out of the list

## 0.1.66

- The recycle bin rechecks retention before deleting videos so switching to Never stops queued cleanup
- Videos recovered after an interruption keep their original deletion date and receive a full new retention period
- Recovery and cleanup no longer wait for playback or library scans to finish. Errors appear separately and unrelated videos can still expire on schedule
- Improved compatibility with older recovery logs so conflicting records no longer block unrelated file operations

## 0.1.65

- Interrupted recycle bin operations are recovered before library scans. Videos returned to the bin after an interrupted restore get a fresh retention period to prevent immediate deletion
- Recycle bin operations retry when another window holds the lock. Deletion retries use separate temporary folders
- Fixed undo losing playlist order or Play Next when pressing Previous at the start of the queue or Next at the end

## 0.1.64

- Added a final file identity check before permanent deletion and coordinated recycle bin operations across windows
- Improved recovery after interrupted moves and restores. Library records are preserved when a file disappears unexpectedly, and pending cleanup is reported separately
- Fixed undo playing the wrong video or overriding a newer Play Next request
- Folder moves now use actual file sizes to match playback history. Some same-disk moves can proceed without an undo snapshot, with a warning

## 0.1.63

- Fixed recycle bin records disappearing after a failed deletion and restart. Restore and check older files with unverified identities before deleting them
- Videos can be restored if only their modification time changed. Review individual batch failures and retry them
- Undo now runs in the background and restores playlist order, Play Next and the Repeat One queue
- Fixed delayed folder scans restarting playback after the sleep timer expired
- Folder scans during moves can be cancelled. Same-disk moves of folders containing symbolic links can now be undone

## 0.1.62

- The recycle bin checks file identity to avoid deleting replacement files. Items added by earlier versions require manual cleanup
- Batch restores and deletions run in the background with progress and cancellation. Searching deselects hidden videos
- Removing the last video in shuffle mode no longer replays a previous video. Undo restores playback order, position and pause state
- Fixed autoplay when a short video ends before its folder finishes scanning. Improved Play Next, drag sorting and file size totals
- Undoing a library move checks for changed files and folders. Fixed playback history left behind when exiting multi-view

## 0.1.61

- Fixed a risk of deleting the wrong video when using the recycle bin in multiple windows. Failed moves and restores now try to put the file back safely
- Restoring a video under a numbered filename keeps its progress, bookmarks and play count. Restoring after a library reset also avoids mixing up videos
- Fixed a crash when adding videos after opening an empty folder in shuffle mode. Repeat One resumes the original video after Play Next or Play Later
- Playlist totals update incrementally. The recycle bin loads thumbnails in the background and limits the number it keeps in memory

## 0.1.60

- The playlist no longer holds the same file twice: dropping in a video that's already there moves it to its new place

## 0.1.59

- Dragging videos onto a playing video splits the window in two: drop on the top half to play them now, on the bottom half to play them right after the current video without stopping it
- Dropping a subtitle file on the window adds it to the video that's playing instead of replacing the playlist

## 0.1.58

- Sorting by name matches the system: the same as Explorer on Windows and Finder on macOS. Chinese goes by pinyin, and symbols come before digits and letters. The playlist, the library, the folders view and the recycle bin all use this order

## 0.1.57

- The playlist shows the whole list's total duration and size; hover them for the number of files and any not counted yet

## 0.1.56

- Rotating the picture now applies to the current video only: the next video opens upright, as with crop and zoom

## 0.1.55

- Videos no longer stall for a moment as they start, most noticeable when the next video plays on its own
- A favorite that failed to open no longer makes a later open of the same file jump to the favorited moment
- After stopping, the marks in the sidebar no longer show the stopped video

## 0.1.54

- Favoriting with the star or Ctrl/⌘+D while playing notes the moment it was at. In the favorites, the card shows that moment, and playing it starts there
- With several windows open, "Restart now" for an update also goes on with the video that was playing
- With "clear on exit" on, an update restart no longer leaves the playing file's path behind
- The playlist hover card reads the file size without holding up the window, and shows a file's new size when it grows

## 0.1.53

- Hovering a row in the playlist shows a card with the full file name, its folder, the file size and the duration
- After "Restart now" for an update, the new version goes on with the video that was playing, from where it was (this takes effect from the next update on, as the old version starts it)

## 0.1.52

- With shuffle and list loop both on, deleting the last video in the shuffle order keeps playing the others instead of sometimes stopping
- Undo plays only the video that was deleted, never another file that took its name
- When moving to the recycle bin fails, the video goes back to its place in the playlist

## 0.1.51

- After deleting the playing video, what plays next matches Next: a video queued with Play next first, shuffle order when shuffling, and back to the first one when list loop deletes the last
- A library folder that contains the recycle bin no longer brings deleted videos back when it's scanned
- Esc closes the delete-for-good dialog on its own, and Enter no longer confirms it
- Undo after restoring a video from the Recycle bin page plays it instead of showing an error
- File sizes in the recycle bin match the player's top bar

## 0.1.50

- The player's top bar shows the video's file size
- A new delete button on the top bar (or Delete, ⌘ + Backspace on macOS) moves the playing video to the recycle bin and plays the next one; it can be undone for 5 seconds. The file stays on the same disk, with its progress, tags and favorites
- A new Recycle bin page in Settings: search, sort, restore or delete for good one video or a selection, restore or empty everything at once, and empty automatically after 7 days, 30 days or never

## 0.1.48

- Switching Several windows takes effect in every open window at once, without a restart
- After the first window closes, another open window takes over receiving files. With Several windows off, a double-clicked video plays in an open window instead of starting a new one

## 0.1.47

- The player's top bar has a Several windows switch next to Multi-view, so it no longer takes a trip to Settings

## 0.1.46

- Windows in-app updates now download through `reqwest` and use system proxy settings
- Updates fetch the installer and checksums in parallel and try to resume interrupted downloads. The interface shows download speed and when the update is being verified and prepared

## 0.1.45

- Temporary problems such as a full disk or a read-only library no longer lose the moves left unrecorded at the last exit. They're applied on a later scan, so the videos keep their tags and watch history
- When a busy database keeps the library from being cleared, a file move in progress is no longer interrupted

## 0.1.44

- Dragging or clicking the seek bar no longer flashes a SEEK time message in the middle of the screen

## 0.1.43

- When a changed video gets a new thumbnail, the old thumbnail file is deleted, so thumbnails no longer take up more and more space

## 0.1.42

- Fixed moving or renaming videos on exFAT and FAT external drives on macOS
- When a busy database keeps the library from being cleared, you're asked to try again. "Forgot password" removes the password only once the library is actually cleared, and thumbnails are kept
- A damaged move record left from the last exit no longer stops library scans

## 0.1.41

- The playlist shows each item's duration and can sort by name, file size or duration in either direction. Playback continues while sizes and durations load
- Right-click an item and choose Play next to queue it once. It plays at the end of the current item or when you skip forward, then the original queue continues
- Fixed a library issue that could attach a move to the wrong video. Move records waiting at shutdown are recovered before the next scan
- Library scans retry when the database is busy. You can keep using the interface while the move destination picker loads
- Fixed playback shortcuts being blocked by a pending update or losing their modifiers when keys are released quickly

## 0.1.40

- More behind-the-scenes cleanup of the library, Manage page, multi-view and settings code. Nothing you see changes

## 0.1.39

- Moving files with the same name at the same time preserves both copies. Cross-drive moves leave new or changed source files in place. Undo tries to restore the original filename first
- Private mode applies to every video in Multi-view. Turning it off no longer saves playback progress from the private session
- Clearing the library or removing a folder no longer lets old scan results or favorites attach to the wrong videos. Removing a subfolder keeps videos still covered by a watched parent folder
- Watch time is split correctly at the hour and at midnight. Press Esc in borderless Multi-view to restore the window frame

## 0.1.38

- Reorganized the player window's code behind the scenes. Nothing you see changes, but future fixes and improvements get easier and safer

## 0.1.36

- Watch statistics gain All and Custom ranges: pick start and end days on a calendar, or this week, last week, this month, last month, the last 90 days or this year in one click
- The charts follow the range: over long ranges the bars group by week or month, and the grid below becomes a calendar with one cell per day, plus your usual hours and longest run
- The Library button, the tags and the Multi-view switch at the top of the player now line up, and Chinese text no longer sits a little high

## 0.1.35

- New watch statistics (Settings → Statistics): how long you watched each day over the last 7 or 30 days, and at what times. Only how long and when is recorded, never what; private mode isn't counted
- Chinese text now lines up with Latin letters and numbers next to it
- The mouse wheel no longer changes the volume while the quick settings panel is open
- "More settings" in the quick settings panel is now a button

## 0.1.34

- In private mode the window title shows only TinyPlayer, so the film name no longer appears in the Dock, the taskbar or window switchers
- With the theme set to System, the interface goes back to light after playback on a light system
- Once the title bar fades out during playback, its window buttons can no longer be clicked by accident
- Moving a large folder while the library scans no longer freezes the window
- The welcome page shows up to five recent videos as the window's width allows, and no longer overlaps in short windows

## 0.1.33

- Apple macOS-inspired UI overhaul: refined dark graphite and light ceramic palettes with Apple Blue accents and Apple Green switches, Liquid Glass floating playback dock, and crisp monochrome transport controls
- Native window titlebar now automatically matches dark mode during playback on macOS and Windows, shows the playing video's title without duplicating it in the overlay while windowed, and smoothly auto-hides when idle in playback and multi-view modes
- Upgraded the welcome page with Apple TV-style Continue Watching cards, and unified the quick panel, settings modal, media library, and multi-view bar with inset grouped cards, native segmented controls, and Finder-style rounded sidebar items

## 0.1.32

- The seek bar now spans the full width of the player for more precise scrubbing; the bottom control bar scales with the window and displays the current and total time on its left

## 0.1.31

- New "Show in folder": while playing, click the folder button after the title or press Ctrl/⌘+E to open the video's folder in Finder or Explorer with the file selected; in multi-view it works on the selected video

## 0.1.30

- Moving files or changing settings while the library scans no longer freezes the window; if the database is busy, the change is saved a moment later, and before quitting
- Videos whose reading timed out get their thumbnail on the next scan
- Seek-bar previews give up after three tries on files that have no frame to show, instead of reopening them in the background

## 0.1.29

- Moving files or changing settings while the library is scanning is saved reliably again; moving onto a name an old entry still held no longer loses progress and bookmarks
- An empty library shows how to add a folder again
- Slow videos keep their length and resolution when reading them times out; a seek-bar preview that failed is tried again
- With one video enlarged in multi-view, linked play reaches only that video, and the others stay paused
- In multi-view, keys no longer reach the videos while settings are open; your own collection names show as typed; the shortcut list includes Z

## 0.1.28

- Modern tech-minimal UI redesign: Obsidian dark and Ceramic light themes with cyan accent, a centered floating glass control island, smooth gradient vignettes, and rounded pill badges for top telemetry, OSD, and resume prompts
- Unified the quick panel, settings modal, idle launch page, media library, and playlist sidebar with pill segmented controls, modern toggles, and luminous sliders
- Multi-view now lets you expand any screen to fill the entire player window with one click (mini-bar button or Z) and return to the original multi-view layout via the one-click "Back to multi-view" pill or Esc
- Expanding a screen in multi-view automatically pauses other screens and starts playing the focused screen, then resumes the auto-paused screens when restoring multi-view

## 0.1.27

- Fixed crashes when hovering long chapter titles on a narrow seek bar, getting stuck after entering full screen from picture-in-picture, and losing window placement when leaving picture-in-picture
- Fixed multi-view floating windows being covered by underlying controls, drag-and-drop highlights being hidden, Tab focus getting stuck after closing the active pane, and unreadable text in light theme
- Fixed clearing the library leaving custom collections behind, background file moves not recording after leaving the library, and Manage search ignoring tags
- Stopped shortcuts from firing in dialogs or idle views; made the settings panel scrollable with 21:9 aspect ratio; elided long top-bar titles; sped up opening files from outside
- Hardened libmpv lifecycle, background probing, and scanner cleanup

## 0.1.26

- The window opens smaller by default (854×480), in the middle of the screen
- New Remember window layout switch (Settings → Interface): off, every start opens the small default window
- Closing a multi-view pane now frees its video memory, and closed panes no longer keep decoding in the background

## 0.1.25

- Borderless playback shows only the video, even when paused: move the pointer to the top for the title and window buttons (now with minimize), to the bottom for playback controls, or to the middle of the right edge for the playlist. They hide again when you move away
- Multi-view supports borderless playback too; press H to toggle it
- A borderless window can now be minimized on macOS

## 0.1.24

- New "Several windows" switch (Settings → Interface, off by default): with it on, opening a video starts another, independent player window, and Ctrl/⌘+N opens an empty one. Each window plays on its own and they share the library, the history and the settings
- Windows changing settings at the same time no longer overwrite each other, and progress written at the same time is waited for instead of lost

## 0.1.23

- The library is much faster: with a large library (tens of thousands of videos) and many favorites, favoriting, tagging and coming back to the library after playback no longer freeze for seconds
- Thumbnails load in the background, so scrolling the library is smoother
- The move dialog is smoother, even with many folders or a target on an external drive
- Multi-view uses less with a very long playlist

## 0.1.22

- New sleep timer: on the quick panel's "Timer" page, pick 15 to 90 minutes to pause by itself, or stop when the current video ends
- New "Focus sound" switch in multi-view: only the selected video has sound and the others are muted; the sound follows the selection
- In multi-view, the , and . keys step the selected video frame by frame
- Fixed the "Add a video" menu of an empty multi-view slot not appearing where it was clicked

## 0.1.21

- In multi-view, double-clicking a video, pressing F or clicking the button at the right end of its control bar makes it fill its own slot with the black bars cropped away, instead of going to the monitor's full screen; double-click again or press Esc to see the whole video
- New English documentation

## 0.1.20

- Updated how the packages are built and released; the player works the same as 0.1.19

## 0.1.19

- In multi-view, a file dropped onto a slot replaces that slot's video, and the slot is outlined while dragging
- Multi-view can't be turned off while several videos are playing; with one left, turning it off makes it ordinary playback that carries on from where it was

## 0.1.18

- In multi-view, the × at the right end of each slot's title bar closes its video and brings back the empty "Add a video" screen, keeping the layout; the main slot can be closed too

## 0.1.17

- In multi-view, one video can go full screen on its own: double-click it, press F, or click the full-screen button at the right end of its control bar, and it takes the whole screen while the others keep playing; double-click again or press Esc to go back
- Each slot's control bar and title bar show only while the mouse is over that slot, and hide when the mouse rests; in full screen the pointer hides too
- Each slot's control bar shows the current time and the total length

## 0.1.16

- New multi-view: the "Multi-view" switch in the player's top bar plays up to 4 videos in one window, each with sound and its own progress and volume
- Slots split left-right or top-bottom, dividers drag to resize, titles drag to swap, and a slot can become a small floating window; presets: Single, Left-right, Top-bottom, Grid, 1 + 3, Picture in picture
- Click a video to play or pause it; double-click to enlarge it to the whole area, and double-click again or press Esc to go back
- "Link" keeps play, pause, seeking and speed in step across all slots; the "Progress bar" switch hides each slot's control bar

## 0.1.13

- Right-click a folder in the Folders view or the left folder list to check it for duplicates

## 0.1.12

- Scanning, thumbnails, the duplicate check and copying across disks pause during playback, and carry on back in the library
- The duplicate check can be limited to one folder and its subfolders

## 0.1.11

- The app now opens on the player page; "Open library" goes to the library
- New library password, asked before entering the library; the library can be locked at any time
- Settings can clear the library in one go, without deleting video files
- Quitting stops every background task, so no update process is left behind

## 0.1.10

- Large libraries are much smoother: scrolling and switching pages no longer stutter with tens of thousands of videos
- A new progress bar at the bottom of the library shows scanning and processing progress and the time left
- Thumbnails are made faster, and an interrupted run carries on next time
- The duplicate check is much faster and shows its progress

## 0.1.9

- New "Manage" page in the library: organize videos with folder sets; search matches folders and videos
- The list shows thumbnails, length, size and modified date, and sorts by the column you click
- Videos or whole folders can be cut to another place; videos can be renamed, tagged and added to favorites in batches
- New possible-duplicates check, comparing length, size and name; videos go to the trash only after you confirm
- An unplugged external drive keeps its records, and comes back by itself when plugged in again
- New private mode (Ctrl/⌘ + Shift + P): nothing is recorded and watch history is hidden

## 0.1.8

- New VR panorama mode for watching 180° and 360° videos on an ordinary screen: drag to look around, scroll to zoom
- Side-by-side and top-bottom 3D panoramas are supported, showing the left eye only
- It turns on by itself when the file name has a mark such as 360, 180 or VR, or switch it with V; each video remembers its own setting
- An update is offered for a different build of the same version too

## 0.1.7

- New "Sound" page in Settings to view, change and delete each output device's volume
- Volume per device can be turned off on the "Sound" page

## 0.1.6

- The floating window resizes from its edges and corners, keeping the video's shape, and opens at the last size next time
- On macOS, the floating window follows you to other desktops
- Headphones, speakers and other outputs each keep their own volume, switched along with the device

## 0.1.5

- In-app updates: download and install new versions inside the app, without a browser
- Choose to update now, be reminded later or skip a version; the download can be canceled
- Downloaded updates are verified first, and aren't installed if the check fails
