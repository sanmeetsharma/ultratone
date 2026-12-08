// Optional Spicetify extension for Ultratone. Playback metadata stays on loopback.
(() => {
    "use strict";
    const address = "ws://127.0.0.1:43838/ultratone/spotify/v1";

    function artwork(metadata, small) {
        const candidates = small
            ? [metadata.image_small_url, metadata.image_url, metadata.image_large_url, metadata.image_xlarge_url]
            : [metadata.image_xlarge_url, metadata.image_large_url, metadata.image_url, metadata.image_small_url];
        for (const candidate of candidates) {
            const id = /^(?:spotify:image:|https:\/\/i\.scdn\.co\/image\/)([a-f\d]{40})$/i.exec(candidate || "")?.[1];
            if (id) return "https://i.scdn.co/image/" + id;
        }
        return null;
    }

    function canvasUrl(metadata) {
        const value = metadata["canvas.url"];
        if (typeof value !== "string") return null;
        return /^https:\/\/canvaz\.scdn\.co\/[^\s"'<>]+$/i.test(value) ? value.slice(0, 512) : null;
    }

    function entry(item, small = false) {
        const uri = item?.uri;
        const metadata = item?.metadata || {};
        const title = metadata.title?.trim();
        if (!uri?.startsWith("spotify:") || !title) return null;
        const artists = Object.entries(metadata)
            .filter(([key, value]) => /^artist_name(?::\d+)?$/.test(key) && typeof value === "string" && value.trim())
            .sort(([a], [b]) => Number(a.split(":")[1] || 0) - Number(b.split(":")[1] || 0))
            .map(([, value]) => value.trim());
        return {
            uri: uri.slice(0, 512),
            title: title.slice(0, 250),
            artist: [...new Set(artists)].join(", ").slice(0, 250),
            album: (metadata.album_title || "").slice(0, 250),
            art: artwork(metadata, small),
            canvas: small ? null : canvasUrl(metadata)
        };
    }

    function run() {
        const player = globalThis.Spicetify?.Player;
        if (typeof player?.getProgress !== "function") {
            setTimeout(run, 500);
            return;
        }
        let socket;
        let interval;

        function publish() {
            if (socket?.readyState !== WebSocket.OPEN || socket.bufferedAmount > 200_000) return;
            const queue = globalThis.Spicetify.Queue;
            const item = player.data?.item;
            const current = entry(item) || (queue?.track?.uri === item?.uri ? entry(queue?.track) : null);
            const duration = player.getDuration();
            if (!current || !(duration > 0)) {
                socket.send("null");
                return;
            }
            const next = queue?.track?.uri === current.uri ? queue.nextTracks : null;
            const ahead = Array.isArray(next) ? next.slice(0, 100).map(track => entry(track, true)).filter(Boolean) : null;
            socket.send(JSON.stringify({
                current,
                queue: ahead && (ahead.length || !next.length) ? ahead : null,
                progress_ms: Math.max(0, Math.round(player.getProgress() || 0)),
                duration_ms: Math.round(duration),
                playing: Boolean(player.isPlaying()),
                shuffle: typeof player.getShuffle === "function" ? Boolean(player.getShuffle()) : null,
                repeat: typeof player.getRepeat === "function" ? Number(player.getRepeat()) : null,
                volume: typeof player.getVolume === "function" ? Number(player.getVolume()) : null,
                liked: typeof player.getHeart === "function" ? Boolean(player.getHeart()) : null
            }));
        }

        function connect() {
            socket = new WebSocket(address);
            socket.onopen = () => {
                publish();
                interval = setInterval(publish, 400);
            };
            socket.onmessage = (event) => {
                let cmd;
                try { cmd = JSON.parse(event.data); } catch { return; }
                if (!cmd || typeof cmd.op !== "string") return;
                switch (cmd.op) {
                    case "seek":
                        if (Number.isFinite(cmd.value)) player.seek?.(Math.max(0, Math.round(cmd.value)));
                        break;
                    case "shuffle":
                        player.toggleShuffle?.();
                        break;
                    case "repeat":
                        player.toggleRepeat?.();
                        break;
                    case "volume":
                        if (Number.isFinite(cmd.value)) player.setVolume?.(Math.max(0, Math.min(1, Number(cmd.value))));
                        break;
                    case "like":
                        player.toggleHeart?.();
                        break;
                    case "toggle":
                        player.togglePlay?.();
                        break;
                    case "next":
                        player.next?.();
                        break;
                    case "previous":
                        player.back?.();
                        break;
                }
                setTimeout(publish, 100);
            };
            socket.onclose = () => {
                clearInterval(interval);
                setTimeout(connect, 3_000);
            };
        }

        player.addEventListener("songchange", publish);
        player.addEventListener("onplaypause", publish);
        connect();
    }

    run();
})();
