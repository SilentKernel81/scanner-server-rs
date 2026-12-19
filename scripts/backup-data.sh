#!/usr/bin/env bash
# A copy of a Card Scanner server's data folder, safe to take while the server runs: every
# database through SQLite's online backup (a consistent copy of each, never a torn file), the
# photos and the picture index copied as they are. Keeps the newest KEEP copies.
#
#   scripts/backup-data.sh <data folder> <backup folder> [KEEP=7]
#   e.g. a nightly cron line: 30 3 * * * /opt/card-scanner/scripts/backup-data.sh /var/lib/card-scanner/data /srv/backups/card-scanner
#
# Each database is consistent on its own, not with the others (a card added between two of
# them may be in one copy only). For one moment for everything, use Admin > Download server
# backup (restored with `card-server restore-server-backup`). To restore this copy: stop the
# server, put the folder back as the data folder, start it.
# Not copied: the card catalog (downloads again), logs, the web cache.
# Keep the copies private: server.db holds password hashes and live sessions.
set -euo pipefail

DATA="${1:?usage: $0 <data folder> <backup folder> [keep]}"
DEST_ROOT="${2:?usage: $0 <data folder> <backup folder> [keep]}"
KEEP="${3:-7}"
command -v sqlite3 >/dev/null || { echo "sqlite3 is needed" >&2; exit 1; }
[ -f "$DATA/server.db" ] || { echo "$DATA holds no server.db: not a Card Scanner data folder" >&2; exit 1; }

STAMP="$(date +%Y-%m-%d_%H-%M-%S)"
DEST="$DEST_ROOT/card-scanner-$STAMP"
TMP="$DEST.partial"
umask 077
mkdir -p "$TMP"

backup_db() {   # <source db> <target db>
    mkdir -p "$(dirname "$2")"
    sqlite3 "file:$1?mode=ro" ".timeout 10000" ".backup '$2'"
}

backup_db "$DATA/server.db" "$TMP/server.db"
for dir in "$DATA"/users/*/; do
    [ -d "$dir" ] || continue
    user="$(basename "$dir")"
    for db in collection.db arena_inventory.db others.db; do
        [ -f "$dir$db" ] && backup_db "$dir$db" "$TMP/users/$user/$db"
    done
    for photos in captures captures_full review; do
        [ -d "$dir$photos" ] && { mkdir -p "$TMP/users/$user"; cp -a "$dir$photos" "$TMP/users/$user/"; }
    done
done
[ -d "$DATA/image_index" ] && cp -a "$DATA/image_index" "$TMP/"

mv "$TMP" "$DEST"
echo "Copied to $DEST ($(du -sh "$DEST" | cut -f1))"

# The newest KEEP stay
ls -1d "$DEST_ROOT"/card-scanner-*/ 2>/dev/null | grep -v '\.partial/$' | sort -r | tail -n +"$((KEEP + 1))" | while read -r old; do
    rm -rf "$old"
done
