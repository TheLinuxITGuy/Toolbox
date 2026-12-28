# TLIG YouTube Updater

Bulk edit your YouTube video descriptions and your own comments, with a preview
before anything is written and undo afterwards.

## Google setup (once)

1. In [Google Cloud Console](https://console.cloud.google.com/), enable **YouTube Data API v3**.
2. On the OAuth consent screen, add your own account as a test user.
3. Create an **OAuth client ID** of type **Desktop app** and download the JSON.

## Build and run

On Linux (needs Rust 1.92 or newer):

```bash
make install
```

On macOS:

```bash
cargo run --release
```

## Use

1. In **Settings**, drop the secret JSON onto the window and choose **Add**.
2. **Videos:** load your videos, then search by title or date and tick the ones to change.
   **Protect** keeps a video from ever being changed.
3. **Edit:** find and replace, replace all, or add to the top or bottom.
   Templates save your usual text. `{title}`, `{url}`, `{date}` and `{chapters}`
   are filled in per video (not in find and replace).
4. **Review:** check the differences and apply.

**Link check** finds dead links in the ticked videos. **History** undoes a run and
resumes changes left over when the daily quota ran out.

The first load opens your browser to sign in.

## Good to know

- The API can't pin comments. It can edit your pinned comment; try one video first and check the pin.
- Each edit costs 50 quota units, so about 200 edits a day on the usual limit.
  The rest waits under **History** until you resume it.
- While the consent screen is in testing, Google ends the login after 7 days
  and the app asks you to sign in again.
- Everything is kept in `~/.config/tlig-yt-updater/`, including a backup of the
  old text from each run. Never commit your secret.
