# TLIG YouTube Updater

Bulk find and replace across your YouTube video descriptions and your own
comments, with a preview before anything is written.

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

1. Drop the secret JSON onto the window and choose **Add**.
2. Choose **Find and replace** and enter your rules, or **Replace all** and type
   the whole new description, comment, or both. Empty boxes are left alone.
3. **Preview changes**, untick or **Protect** anything to leave alone, then **Apply**.

The first preview opens your browser to sign in.

## Good to know

- The API can't pin comments. It can edit your pinned comment; try one video first and check the pin.
- Each edit costs 50 quota units, so about 200 edits a day on the usual limit.
  Preview again the next day to continue.
- While the consent screen is in testing, Google ends the login after 7 days
  and the app asks you to sign in again.
- Everything is kept in `~/.config/tlig-yt-updater/`, including a backup of the
  old text before each apply. Never commit your secret.
