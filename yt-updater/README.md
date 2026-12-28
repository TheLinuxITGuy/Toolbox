# TLIG YouTube Updater

Bulk edit your YouTube video descriptions and your own comments from one desktop
app. You see every change before it is written, and you can undo it afterwards.
Built in Rust with egui.

![The Videos page, with videos ticked for editing](screenshots/videos.png)

The screenshots use sample data.

## Features

### Pick your videos
* Loads every upload on your channel.
* Search by title and filter by date range.
* Tick exactly the videos you want to change. Nothing starts ticked.
* **Protect** a video so that neither it nor its comments are changed.

### Four ways to edit
* **Find and replace** with as many rules as you like.
* **Replace all** to swap the whole description, comment, or both.
* **Add to top** or **Add to bottom**, without repeating text that is already there.

![The Edit page](screenshots/edit.png)

### Save time
* **Templates** store your usual description and comment.
* **Placeholders** `{title}`, `{url}`, `{date}` and `{chapters}` are filled in for each video
  (not in find and replace).
* **Keep chapters** carries each video's timestamps over during Replace all.
* **Post missing comments** adds your comment where you don't have one yet.

### Stay safe
* **Review** shows the old and new lines before anything is written.
* Text edited since the preview is left alone, and an empty result never blanks a description.
* The old text is backed up, and **History** undoes a whole run.
* Videos with several of your comments start unticked in Replace all and Add modes.

![The Review page](screenshots/review.png)

### Upkeep
* **Link check** finds dead links in your descriptions and starts a rule to replace them.
* **Queue** keeps unfinished changes when the daily quota runs out or your connection drops,
  so you can resume later.
* **Color themes**, including following your Omarchy theme.

![The Link check page](screenshots/links.png)

![The History page](screenshots/history.png)

## Google setup (once)

1. In [Google Cloud Console](https://console.cloud.google.com/), enable **YouTube Data API v3**.
2. On the OAuth consent screen, add your own account as a test user.
3. Create an **OAuth client ID** of type **Desktop app** and download the JSON.

## Build and run

You need Rust 1.92 or newer.

On Linux, install it into `~/.local`:

```bash
make install
```

Or run it directly, which also works on macOS:

```bash
cargo run --release
```

Then open **Settings**, choose **Choose file…** and pick the secret JSON.
The first time you load your videos, your browser opens to sign in.

## Good to know

* The YouTube API can't pin comments. Pin new ones in YouTube, and check that an
  edited pinned comment is still pinned.
* Each write costs 50 quota units, so about 200 writes a day on the usual limit.
* Undoing a posted comment deletes it.
* While the consent screen is in testing, Google ends the login after 7 days
  and the app asks you to sign in again.
* Everything is kept in `~/.config/tlig-yt-updater/`. Never commit your secret.

## License

[MIT](LICENSE)
