package dev.lumen.screencast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.app.RemoteInput;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.os.Bundle;
import android.os.Parcelable;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;
import android.util.Log;
import java.io.ByteArrayOutputStream;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

/**
 * Reads the phone's notifications for linked PCs, once the person allows it in Android's settings, and acts
 * on them for the PC: dismiss, press a button (with a typed reply), open. Rust decides what is sent.
 */
public class LumenNotifications extends NotificationListenerService {

    private static final String TAG = "LumenNotifications";
    private static final int ICON_SIZE = 64;
    /** The most chat messages or inbox lines one notification carries to the PC. */
    private static final int MAX_LINES = 5;

    private static volatile LumenNotifications connected;
    /** Apps whose icon Rust already has. */
    private final Set<String> iconsGiven = new HashSet<>();
    /**
     * Notifications on the phone now, to tell a new one from an update, with the time of the newest chat message
     * already passed on (0 when it isn't a chat).
     */
    private final Map<String, Long> shown = new HashMap<>();
    private volatile String lastScreenshotToken;

    static boolean isConnected() {
        return connected != null;
    }

    @Override
    public void onListenerConnected() {
        connected = this;
        LinkService.syncIfNeeded(this);
        Log.i(TAG, "Reading notifications");
    }

    @Override
    public void onListenerDisconnected() {
        if (connected == this) connected = null;
    }

    @Override
    public void onNotificationPosted(StatusBarNotification posted) {
        Notification notification = posted.getNotification();
        if ((notification.flags & Notification.FLAG_GROUP_SUMMARY) != 0) return;
        Bundle extras = notification.extras;
        String key = posted.getKey();
        Long passedOn = shown.get(key);
        boolean update = passedOn != null;
        CharSequence title = extras.getCharSequence(Notification.EXTRA_TITLE);
        CharSequence text = extras.getCharSequence(Notification.EXTRA_BIG_TEXT);
        if (text == null) text = extras.getCharSequence(Notification.EXTRA_TEXT);
        CharSequence[] lines = extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES);
        if (lines != null && lines.length > 0) text = firstLines(lines);
        Chat chat = Chat.of(extras, update ? passedOn : 0);
        boolean nothingNew = false;
        if (chat != null) {
            if (chat.title != null) title = chat.title;
            text = chat.text;
            nothingNew = !chat.news;
            shown.put(key, Math.max(chat.newest, update ? passedOn : 0));
        } else {
            shown.put(key, 0L);
        }
        boolean ongoing = posted.isOngoing() || !posted.isClearable();
        Ranking ranking = rankingOf(key);
        boolean isPrivate = isPrivate(notification, ranking);
        // A chat updated with no new message from someone else (say, the person's own reply) makes no sound.
        boolean silent = nothingNew || isSilent(notification, ranking, update);
        Notification.Action[] actions = notification.actions == null ? new Notification.Action[0] : notification.actions;
        String[] titles = new String[actions.length];
        boolean[] replies = new boolean[actions.length];
        for (int i = 0; i < actions.length; i++) {
            titles[i] = actions[i].title == null ? "" : actions[i].title.toString();
            RemoteInput[] inputs = actions[i].getRemoteInputs();
            replies[i] = inputs != null && inputs.length > 0;
        }
        String app = posted.getPackageName();
        maybeSendScreenshot(posted, notification, extras, ranking, app);
        byte[] icon = null;
        if (iconsGiven.add(app)) icon = iconOf(app);
        Bridge.notificationPosted(key, app, labelOf(app), str(title), str(text), posted.getPostTime(),
            isPrivate, silent, ongoing, titles, replies, icon);
    }

    @Override
    public void onNotificationRemoved(StatusBarNotification removed) {
        shown.remove(removed.getKey());
        Bridge.notificationRemoved(removed.getKey());
    }

    /** Forwards screenshots from system screenshot notifications when clipboard sync is enabled. */
    private void maybeSendScreenshot(StatusBarNotification posted, Notification notification, Bundle extras, Ranking ranking, String app) {
        if (extras == null || Bridge.clipWanted() == 0) return;
        Icon pictureIcon = pictureIconOf(extras);
        Bitmap pictureBitmap = pictureBitmapOf(extras);
        String channelId = notification.getChannelId();
        if (channelId == null && ranking != null && ranking.getChannel() != null) {
            channelId = ranking.getChannel().getId();
        }
        String template = extras.getString(Notification.EXTRA_TEMPLATE);
        if (!ScreenshotNotification.matches(app, channelId, template, posted.isOngoing(), pictureIcon != null || pictureBitmap != null)) {
            return;
        }
        if (!ScreenshotNotification.isFresh(notification.when, posted.getPostTime(), System.currentTimeMillis())) {
            return;
        }
        String uri = null;
        if (pictureIcon != null && (pictureIcon.getType() == Icon.TYPE_URI || pictureIcon.getType() == Icon.TYPE_URI_ADAPTIVE_BITMAP)) {
            uri = String.valueOf(pictureIcon.getUri());
        }
        String token = ScreenshotNotification.dedupToken(posted.getKey(), uri, notification.when, posted.getPostTime());
        if (Objects.equals(token, lastScreenshotToken)) return;
        lastScreenshotToken = token;
        PhoneLink.sendNotificationPicture(this, pictureIcon, pictureBitmap);
    }

    private static Icon pictureIconOf(Bundle extras) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return extras.getParcelable(Notification.EXTRA_PICTURE_ICON, Icon.class);
        }
        return legacyParcelable(extras, Notification.EXTRA_PICTURE_ICON, Icon.class);
    }

    private static Bitmap pictureBitmapOf(Bundle extras) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return extras.getParcelable(Notification.EXTRA_PICTURE, Bitmap.class);
        }
        return legacyParcelable(extras, Notification.EXTRA_PICTURE, Bitmap.class);
    }

    @SuppressWarnings("deprecation")
    private static <T extends Parcelable> T legacyParcelable(Bundle extras, String key, Class<T> type) {
        Parcelable value = extras.getParcelable(key);
        return type.isInstance(value) ? type.cast(value) : null;
    }

    static void dismiss(String key) {
        LumenNotifications service = connected;
        if (service != null) service.cancelNotification(key);
    }

    static void act(String key, int index, String reply, boolean hasReply) {
        LumenNotifications service = connected;
        if (service == null) return;
        StatusBarNotification posted = service.find(key);
        if (posted == null) return;
        Notification.Action[] actions = posted.getNotification().actions;
        if (actions == null || index < 0 || index >= actions.length) return;
        Notification.Action action = actions[index];
        try {
            RemoteInput[] inputs = action.getRemoteInputs();
            if (hasReply && inputs != null && inputs.length > 0) {
                Intent intent = new Intent();
                Bundle results = new Bundle();
                for (RemoteInput input : inputs) results.putCharSequence(input.getResultKey(), reply);
                RemoteInput.addResultsToIntent(inputs, intent, results);
                action.actionIntent.send(service, 0, intent);
            } else {
                action.actionIntent.send();
            }
        } catch (PendingIntent.CanceledException e) {
            Log.i(TAG, "The notification's button is gone");
        }
    }

    static void open(String key) {
        LumenNotifications service = connected;
        if (service == null) return;
        StatusBarNotification posted = service.find(key);
        PendingIntent intent = posted == null ? null : posted.getNotification().contentIntent;
        if (intent == null) return;
        try {
            intent.send();
        } catch (PendingIntent.CanceledException e) {
            Log.i(TAG, "The notification can't be opened anymore");
        }
    }

    private StatusBarNotification find(String key) {
        try {
            StatusBarNotification[] found = getActiveNotifications(new String[] { key });
            return found != null && found.length > 0 ? found[0] : null;
        } catch (RuntimeException e) {
            return null;
        }
    }

    /**
     * A chat notification's messages from others that the PC hasn't had yet, by who sent them when more than two
     * people talk. Chat apps keep earlier messages in each update, so sending them all would repeat them.
     */
    private static final class Chat {
        CharSequence title;
        String text;
        long newest;
        boolean news;

        static Chat of(Bundle extras, long after) {
            Parcelable[] bundles = extras.getParcelableArray(Notification.EXTRA_MESSAGES);
            if (bundles == null || bundles.length == 0) return null;
            CharSequence conversation = extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE);
            List<CharSequence> senders = new ArrayList<>();
            List<CharSequence> bodies = new ArrayList<>();
            List<Long> times = new ArrayList<>();
            Set<String> people = new HashSet<>();
            Chat chat = new Chat();
            for (Parcelable parcel : bundles) {
                if (!(parcel instanceof Bundle)) continue;
                Bundle message = (Bundle) parcel;
                CharSequence body = message.getCharSequence("text");
                if (body == null) continue;
                long time = message.getLong("time");
                chat.newest = Math.max(chat.newest, time);
                CharSequence sender = senderOf(message);
                // No sender: the person's own message, written on the phone.
                if (sender == null) continue;
                senders.add(sender);
                bodies.add(body);
                times.add(time);
                people.add(sender.toString());
            }
            boolean named = conversation != null || extras.getBoolean(Notification.EXTRA_IS_GROUP_CONVERSATION) || people.size() > 1;
            chat.title = conversation;
            ArrayDeque<String> picked = new ArrayDeque<>();
            String last = "";
            for (int i = 0; i < bodies.size(); i++) {
                String line = named ? senders.get(i) + ": " + bodies.get(i) : bodies.get(i).toString();
                last = line;
                if (times.get(i) <= after) continue;
                picked.addLast(line);
                if (picked.size() > MAX_LINES) picked.removeFirst();
            }
            chat.news = !picked.isEmpty();
            chat.text = chat.news ? String.join("\n", picked) : last;
            return chat;
        }

        private static CharSequence senderOf(Bundle message) {
            Parcelable person = message.getParcelable("sender_person");
            if (person instanceof Person && ((Person) person).getName() != null) return ((Person) person).getName();
            return message.getCharSequence("sender");
        }
    }

    private static String firstLines(CharSequence[] lines) {
        StringBuilder text = new StringBuilder();
        for (int i = 0; i < lines.length && i < MAX_LINES; i++) {
            if (lines[i] == null) continue;
            if (text.length() > 0) text.append('\n');
            text.append(lines[i]);
        }
        return text.toString();
    }

    private Ranking rankingOf(String key) {
        try {
            Ranking ranking = new Ranking();
            RankingMap rankings = getCurrentRanking();
            return rankings != null && rankings.getRanking(key, ranking) ? ranking : null;
        } catch (RuntimeException e) {
            return null;
        }
    }

    /**
     * Whether the notification's content was hidden on purpose, by the app or by the person. Android makes every
     * notification "private" unless the app says otherwise, so that alone means nothing: what counts is a secret
     * notification, an app that wrote a separate lock-screen version, or a channel set to hide its content.
     */
    private static boolean isPrivate(Notification notification, Ranking ranking) {
        if (notification.visibility == Notification.VISIBILITY_SECRET) return true;
        if (notification.visibility == Notification.VISIBILITY_PRIVATE && notification.publicVersion != null) return true;
        NotificationChannel channel = ranking == null ? null : ranking.getChannel();
        if (channel == null) return false;
        int lockScreen = channel.getLockscreenVisibility();
        return lockScreen == Notification.VISIBILITY_PRIVATE || lockScreen == Notification.VISIBILITY_SECRET;
    }

    /**
     * Whether the phone itself stays quiet for it. Since Android 8 the sound comes from the notification's channel
     * and its importance, which the person can change, not from the notification.
     */
    private static boolean isSilent(Notification notification, Ranking ranking, boolean update) {
        if (update && (notification.flags & Notification.FLAG_ONLY_ALERT_ONCE) != 0) return true;
        if (ranking == null) return false;
        if (ranking.getImportance() < NotificationManager.IMPORTANCE_DEFAULT) return true;
        NotificationChannel channel = ranking.getChannel();
        return channel != null && channel.getSound() == null && !channel.shouldVibrate();
    }

    private String labelOf(String app) {
        try {
            PackageManager packages = getPackageManager();
            ApplicationInfo info = packages.getApplicationInfo(app, 0);
            return packages.getApplicationLabel(info).toString();
        } catch (PackageManager.NameNotFoundException e) {
            return app;
        }
    }

    private byte[] iconOf(String app) {
        Bitmap bitmap = Bridge.drawIcon(app, ICON_SIZE);
        if (bitmap == null) return null;
        ByteArrayOutputStream png = new ByteArrayOutputStream();
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, png);
        bitmap.recycle();
        return png.toByteArray();
    }

    private static String str(CharSequence text) {
        return text == null ? "" : text.toString();
    }
}
