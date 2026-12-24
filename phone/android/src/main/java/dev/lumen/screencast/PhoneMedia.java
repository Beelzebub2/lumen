package dev.lumen.screencast;

import android.content.ComponentName;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.media.MediaMetadata;
import android.media.session.MediaController;
import android.media.session.MediaSession;
import android.media.session.MediaSessionManager;
import android.media.session.PlaybackState;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Base64;
import android.util.Log;
import java.io.ByteArrayOutputStream;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** What plays on this phone, for linked PCs to show and control. Android tells apps that may read notifications. */
final class PhoneMedia {

    private static final String TAG = "LumenMedia";
    private static final int MOST = 4;
    private static final int COVER = 160;
    private static final long SETTLE_MS = 150;

    private static final Handler main = new Handler(Looper.getMainLooper());
    // Main thread only.
    private static Context context;
    private static boolean wanted;
    private static boolean watching;
    private static final Map<MediaSession.Token, MediaController> players = new HashMap<>();
    private static final Map<MediaSession.Token, MediaController.Callback> callbacks = new HashMap<>();
    /** The cover made last, and from what. */
    private static Bitmap coverOf;
    private static String cover;

    private static final MediaSessionManager.OnActiveSessionsChangedListener sessions = PhoneMedia::follow;
    private static final Runnable report = PhoneMedia::report;

    private PhoneMedia() {
    }

    /** Follows the players while `on`, as far as Android lets Lumen; call again when that may have changed. */
    static void watch(Context appContext, boolean on) {
        main.post(() -> {
            context = appContext;
            wanted = on;
            refresh();
        });
    }

    /** Notification access was given or taken. */
    static void refresh() {
        main.post(() -> {
            if (context == null) return;
            boolean now = wanted && Bridge.notificationAccess();
            if (now == watching) return;
            MediaSessionManager manager = context.getSystemService(MediaSessionManager.class);
            ComponentName listener = new ComponentName(context, LumenNotifications.class);
            try {
                if (now) {
                    manager.addOnActiveSessionsChangedListener(sessions, listener, main);
                    watching = true;
                    follow(manager.getActiveSessions(listener));
                } else {
                    manager.removeOnActiveSessionsChangedListener(sessions);
                    watching = false;
                    follow(new ArrayList<>());
                }
            } catch (SecurityException e) {
                Log.w(TAG, "Android doesn't say what plays", e);
                watching = false;
            }
        });
    }

    private static void follow(List<MediaController> active) {
        List<MediaController> now = active == null ? new ArrayList<>() : active;
        Map<MediaSession.Token, MediaController> before = new HashMap<>(players);
        players.clear();
        for (MediaController player : now) {
            // A PC's own sound is no player of this phone.
            if (context.getPackageName().equals(player.getPackageName())) continue;
            MediaSession.Token token = player.getSessionToken();
            MediaController known = before.remove(token);
            players.put(token, known == null ? player : known);
            if (known != null) continue;
            MediaController.Callback callback = new MediaController.Callback() {
                @Override
                public void onPlaybackStateChanged(PlaybackState state) {
                    soon();
                }

                @Override
                public void onMetadataChanged(MediaMetadata metadata) {
                    soon();
                }

                @Override
                public void onSessionDestroyed() {
                    soon();
                }
            };
            callbacks.put(token, callback);
            player.registerCallback(callback, main);
        }
        for (Map.Entry<MediaSession.Token, MediaController> gone : before.entrySet()) {
            MediaController.Callback callback = callbacks.remove(gone.getKey());
            if (callback != null) gone.getValue().unregisterCallback(callback);
        }
        soon();
    }

    /** A new song changes its title, cover and position one after the other. */
    private static void soon() {
        main.removeCallbacks(report);
        main.postDelayed(report, SETTLE_MS);
    }

    private static boolean plays(MediaController player) {
        PlaybackState state = player.getPlaybackState();
        return state != null && (state.getState() == PlaybackState.STATE_PLAYING || state.getState() == PlaybackState.STATE_BUFFERING);
    }

    private static void report() {
        List<MediaController> shown = new ArrayList<>();
        for (MediaController player : players.values()) {
            PlaybackState state = player.getPlaybackState();
            boolean idle = state == null || state.getState() == PlaybackState.STATE_NONE || state.getState() == PlaybackState.STATE_STOPPED;
            if (!idle || player.getMetadata() != null) shown.add(player);
        }
        shown.sort((a, b) -> {
            int playing = Boolean.compare(plays(b), plays(a));
            return playing != 0 ? playing : Long.compare(updated(b), updated(a));
        });
        JSONArray list = new JSONArray();
        try {
            for (MediaController player : shown.subList(0, Math.min(MOST, shown.size()))) list.put(describe(player, list.length() == 0));
            Bridge.mediaChanged(new JSONObject().put("players", list).toString());
        } catch (JSONException e) {
            Log.w(TAG, "Not described", e);
        }
    }

    private static long updated(MediaController player) {
        PlaybackState state = player.getPlaybackState();
        return state == null ? 0 : state.getLastPositionUpdateTime();
    }

    private static JSONObject describe(MediaController player, boolean withCover) throws JSONException {
        MediaMetadata song = player.getMetadata();
        PlaybackState state = player.getPlaybackState();
        boolean playing = plays(player);
        JSONObject about = new JSONObject()
            .put("id", player.getPackageName())
            .put("app", label(player.getPackageName()))
            .put("title", text(song, MediaMetadata.METADATA_KEY_DISPLAY_TITLE, MediaMetadata.METADATA_KEY_TITLE))
            .put("artist", text(song, MediaMetadata.METADATA_KEY_ARTIST, MediaMetadata.METADATA_KEY_DISPLAY_SUBTITLE))
            .put("playing", playing);
        if (state != null) {
            long can = state.getActions();
            about.put("next", (can & PlaybackState.ACTION_SKIP_TO_NEXT) != 0)
                .put("previous", (can & PlaybackState.ACTION_SKIP_TO_PREVIOUS) != 0)
                .put("seek", (can & PlaybackState.ACTION_SEEK_TO) != 0);
            if (state.getPosition() >= 0) {
                long since = playing ? SystemClock.elapsedRealtime() - state.getLastPositionUpdateTime() : 0;
                about.put("position", Math.max(0, state.getPosition() + (long) (Math.max(0, since) * state.getPlaybackSpeed())));
            }
        }
        long length = song == null ? 0 : song.getLong(MediaMetadata.METADATA_KEY_DURATION);
        if (length > 0) about.put("length", length);
        if (withCover) about.putOpt("cover", cover(song));
        return about;
    }

    private static String text(MediaMetadata song, String... keys) {
        for (String key : keys) {
            CharSequence text = song == null ? null : song.getText(key);
            if (text != null && text.length() > 0) return text.length() > 200 ? text.subSequence(0, 200).toString() : text.toString();
        }
        return "";
    }

    private static String label(String app) {
        PackageManager packages = context.getPackageManager();
        try {
            return packages.getApplicationLabel(packages.getApplicationInfo(app, 0)).toString();
        } catch (PackageManager.NameNotFoundException e) {
            return app;
        }
    }

    /** The song's cover as a small JPEG in base64; null when there is none. */
    private static String cover(MediaMetadata song) {
        if (song == null) return null;
        Bitmap picture = null;
        for (String key : new String[] { MediaMetadata.METADATA_KEY_ALBUM_ART, MediaMetadata.METADATA_KEY_ART, MediaMetadata.METADATA_KEY_DISPLAY_ICON }) {
            if (picture == null) picture = song.getBitmap(key);
        }
        if (picture == null || picture.isRecycled()) return null;
        if (picture == coverOf) return cover;
        float scale = Math.min(1f, (float) COVER / Math.max(picture.getWidth(), picture.getHeight()));
        try {
            Bitmap small = Bitmap.createScaledBitmap(picture, Math.max(1, Math.round(picture.getWidth() * scale)),
                Math.max(1, Math.round(picture.getHeight() * scale)), true);
            ByteArrayOutputStream file = new ByteArrayOutputStream(8 * 1024);
            small.compress(Bitmap.CompressFormat.JPEG, 80, file);
            coverOf = picture;
            cover = Base64.encodeToString(file.toByteArray(), Base64.NO_WRAP);
            return cover;
        } catch (RuntimeException e) {
            return null;
        }
    }

    static void act(String id, String action, long at) {
        main.post(() -> {
            MediaController player = null;
            // An app can have several sessions: the one that plays is meant.
            for (MediaController one : players.values()) {
                if (one.getPackageName().equals(id) && (player == null || plays(one))) player = one;
            }
            if (player == null) return;
            MediaController.TransportControls controls = player.getTransportControls();
            switch (action) {
                case "play":
                    controls.play();
                    break;
                case "pause":
                    controls.pause();
                    break;
                case "next":
                    controls.skipToNext();
                    break;
                case "previous":
                    controls.skipToPrevious();
                    break;
                case "seek":
                    controls.seekTo(at);
                    break;
                default:
            }
        });
    }
}
