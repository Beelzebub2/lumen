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
import android.os.Handler;
import android.os.Looper;
import android.os.Parcelable;
import android.os.SystemClock;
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
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Reads the phone's notifications for linked PCs, once the person allows it in Android's settings, and acts
 * on them for the PC: dismiss, press a button (with a typed reply), open. Rust decides what is sent.
 */
public class LumenNotifications extends NotificationListenerService {

    private static final String TAG = "LumenNotifications";
    private static final int ICON_SIZE = 96;
    /** The most chat messages or inbox lines one notification carries to the PC. */
    private static final int MAX_LINES = 5;
    /** How often something that goes on, such as a download, tells of itself at most, in milliseconds. */
    private static final int LIVE_PACE = 1000;

    private static volatile LumenNotifications connected;
    /** Apps whose icon Rust already has. */
    private final Set<String> iconsGiven = new HashSet<>();
    /** Tracks active notifications and recent chat watermarks to suppress unchanged re-posts. */
    private final NotificationDedup dedup = new NotificationDedup();
    /** What goes on for a while now, by its key. */
    private final Map<String, Going> going = new HashMap<>();
    private final Handler main = new Handler(Looper.getMainLooper());
    /** Reads the pictures and hands notifications to Rust, one after the other and in order. */
    private final ExecutorService worker = Executors.newSingleThreadExecutor(work -> new Thread(work, "notifications"));

    /** Something that goes on: a call, a timer, a download. */
    private static final class Going {
        /** What Rust last heard of it, and when. */
        String kind;
        long toldAt;
        /** The newest of it, while it is too early to tell. */
        StatusBarNotification waiting;
    }

    static boolean isConnected() {
        return connected != null;
    }

    @Override
    public void onListenerConnected() {
        connected = this;
        seedActiveNotifications();
        LinkService.syncIfNeeded(this);
        PhoneMedia.refresh();
        Log.i(TAG, "Reading notifications");
    }

    /** Seeds already-posted unread notifications so they are not re-sent when another chat updates. */
    private void seedActiveNotifications() {
        try {
            StatusBarNotification[] all = getActiveNotifications();
            if (all == null) return;
            for (StatusBarNotification posted : all) {
                Notification notification = posted.getNotification();
                if ((notification.flags & Notification.FLAG_GROUP_SUMMARY) != 0) continue;
                if (!kindOf(posted).equals(NotificationKind.PLAIN)) continue;
                if (posted.isOngoing() || !posted.isClearable()) continue;
                Bundle extras = notification.extras;
                CharSequence title = extras.getCharSequence(Notification.EXTRA_TITLE);
                CharSequence text = extras.getCharSequence(Notification.EXTRA_BIG_TEXT);
                if (text == null) text = extras.getCharSequence(Notification.EXTRA_TEXT);
                CharSequence[] lines = extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES);
                if (lines != null && lines.length > 0) text = firstLines(lines);
                Chat chat = Chat.of(extras, 0);
                if (chat != null) {
                    if (chat.title != null) title = chat.title;
                    text = chat.text;
                    dedup.seed(posted.getKey(), true, chat.newest, str(title), str(text));
                } else {
                    dedup.seed(posted.getKey(), false, 0L, str(title), str(text));
                }
            }
        } catch (RuntimeException e) {
            Log.i(TAG, "Could not seed active notifications");
        }
    }

    @Override
    public void onListenerDisconnected() {
        if (connected == this) connected = null;
    }

    @Override
    public void onDestroy() {
        worker.shutdown();
        super.onDestroy();
    }

    @Override
    public void onNotificationPosted(StatusBarNotification posted) {
        Notification notification = posted.getNotification();
        if ((notification.flags & Notification.FLAG_GROUP_SUMMARY) != 0) return;
        String kind = kindOf(posted);
        String key = posted.getKey();
        Going known = going.get(key);
        if (kind.equals(NotificationKind.LIVE)) {
            // Some change many times a second. The last change always goes out.
            long early = known == null || !kind.equals(known.kind) ? 0 : known.toldAt + LIVE_PACE - SystemClock.uptimeMillis();
            if (early > 0) {
                if (known.waiting == null) main.postDelayed(() -> tellLast(key), early);
                known.waiting = posted;
                return;
            }
        }
        take(posted, kind);
    }

    private void tellLast(String key) {
        Going known = going.get(key);
        StatusBarNotification last = known == null ? null : known.waiting;
        if (last != null) take(last, kindOf(last));
    }

    /** Tells of everything that goes on again, for a PC that just asked. */
    static void tellWhatGoesOn() {
        LumenNotifications service = connected;
        if (service == null) return;
        try {
            StatusBarNotification[] all = service.getActiveNotifications();
            if (all == null) return;
            for (StatusBarNotification posted : all) {
                String kind = kindOf(posted);
                if ((posted.getNotification().flags & Notification.FLAG_GROUP_SUMMARY) == 0 && !kind.equals(NotificationKind.PLAIN)) service.take(posted, kind);
            }
        } catch (RuntimeException e) {
            Log.i(TAG, "Android does not say what goes on");
        }
    }

    private static String kindOf(StatusBarNotification posted) {
        Notification notification = posted.getNotification();
        Bundle extras = notification.extras;
        boolean ongoing = posted.isOngoing() || !posted.isClearable();
        int percent = percentOf(extras);
        return NotificationKind.of(notification.category, extras.getString(Notification.EXTRA_TEMPLATE), extras.getInt("android.callType"), ongoing,
            notification.fullScreenIntent != null, extras.containsKey(Notification.EXTRA_MEDIA_SESSION), PhoneCalls.tells(posted.getPackageName()), percent >= -1 && (ongoing || percent < 100),
            extras.getBoolean(Notification.EXTRA_SHOW_CHRONOMETER));
    }

    private static int percentOf(Bundle extras) {
        return NotificationKind.percent(extras.getInt(Notification.EXTRA_PROGRESS), extras.getInt(Notification.EXTRA_PROGRESS_MAX),
            extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE));
    }

    private void take(StatusBarNotification posted, String kind) {
        Notification notification = posted.getNotification();
        Bundle extras = notification.extras;
        String app = posted.getPackageName();
        String appName = labelOf(app);
        int wanted = Bridge.notificationWanted(app, appName);
        String key = posted.getKey();
        boolean plain = kind.equals(NotificationKind.PLAIN);
        boolean elsewhere = kind.equals(NotificationKind.ELSEWHERE);
        boolean ongoing = posted.isOngoing() || !posted.isClearable();
        Going known = going.get(key);
        // Nobody gets this kind. One that was of another kind before has to end there, so Rust hears of it.
        int bit = elsewhere ? 0 : kind.equals(NotificationKind.RINGING) ? Bridge.WANTS_CALLS : Bridge.WANTS_LIVE;
        if (!plain && (wanted & bit) == 0 && (known == null || kind.equals(known.kind))) {
            dedup.seed(key, false, 0L, "", "");
            return;
        }
        if (plain || elsewhere) {
            going.remove(key);
        } else {
            Going now = new Going();
            now.kind = kind;
            now.toldAt = SystemClock.uptimeMillis();
            going.put(key, now);
        }
        // It only says that something runs, or is told of elsewhere. What went on before is over.
        if (elsewhere || (plain && ongoing)) {
            dedup.seed(key, false, 0L, "", "");
            if (known != null) worker.execute(() -> Bridge.notificationRemoved(key));
            return;
        }
        long after = dedup.chatWatermark(key);
        boolean update = dedup.isKnown(key);
        CharSequence title = extras.getCharSequence(Notification.EXTRA_TITLE);
        CharSequence text = extras.getCharSequence(Notification.EXTRA_BIG_TEXT);
        if (text == null) text = extras.getCharSequence(Notification.EXTRA_TEXT);
        CharSequence[] lines = extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES);
        if (lines != null && lines.length > 0) text = firstLines(lines);
        Chat chat = Chat.of(extras, after);
        boolean nothingNew = false;
        if (chat != null) {
            if (chat.title != null) title = chat.title;
            text = chat.text;
            nothingNew = !chat.news;
        }
        Ranking ranking = rankingOf(key);
        maybeSendScreenshot(posted, notification, extras, ranking, app);
        String named = str(title);
        String said = str(text);
        if (plain && !dedup.shouldSendPlain(key, chat != null, chat != null && chat.news, chat != null ? chat.newest : 0L, named, said)) {
            return;
        }
        if (!plain) {
            dedup.seed(key, chat != null, chat != null ? chat.newest : 0L, named, said);
        }
        boolean isPrivate = isPrivate(notification, ranking);
        // A chat updated with no new message from someone else (say, the person's own reply) makes no sound.
        boolean silent = nothingNew || isSilent(notification, ranking, update);
        List<Button> buttons = buttonsOf(notification);
        String[] titles = new String[buttons.size()];
        boolean[] replies = new boolean[buttons.size()];
        String[] roles = new String[buttons.size()];
        for (int i = 0; i < buttons.size(); i++) {
            titles[i] = str(buttons.get(i).title);
            replies[i] = buttons.get(i).takesText();
            roles[i] = buttons.get(i).role;
        }
        // What counts the time, such as a call, says since when. A timer counts towards a time that is yet to come.
        boolean since = extras.getBoolean(Notification.EXTRA_SHOW_CHRONOMETER) && notification.when > 0 && notification.when < posted.getPostTime();
        long time = since ? notification.when : posted.getPostTime();
        String about = str(extras.getCharSequence(Notification.EXTRA_SUB_TEXT));
        int percent = percentOf(extras);
        boolean newApp = iconsGiven.add(app);
        boolean pictures = (wanted & Bridge.WANTS_PICTURES) != 0;
        worker.execute(() -> {
            byte[] icon = newApp ? iconOf(app) : null;
            byte[] avatar = pictures ? NotificationPictures.avatar(this, notification) : null;
            byte[] picture = pictures && plain ? NotificationPictures.shown(this, notification) : null;
            Bridge.notificationPosted(key, app, appName, named, said, time, isPrivate, silent, ongoing, titles, replies, icon,
                kind, about, percent, roles, avatar, picture);
        });
    }

    @Override
    public void onNotificationRemoved(StatusBarNotification removed) {
        String key = removed.getKey();
        dedup.removed(key);
        going.remove(key);
        // After what is still on its way there.
        worker.execute(() -> Bridge.notificationRemoved(key));
    }

    /** A button of a notification: one of its own, or one that Android adds to a call. */
    private static final class Button {
        final CharSequence title;
        final PendingIntent intent;
        final String role;
        final RemoteInput[] inputs;

        Button(CharSequence title, PendingIntent intent, String role, RemoteInput[] inputs) {
            this.title = title;
            this.intent = intent;
            this.role = role;
            this.inputs = inputs;
        }

        boolean takesText() {
            return inputs != null && inputs.length > 0;
        }
    }

    /** The buttons, in an order that stays the same: a PC tells which one was pressed by its place. */
    private static List<Button> buttonsOf(Notification notification) {
        List<Button> buttons = new ArrayList<>();
        // CallStyle keeps its own buttons apart. They may be among the others too.
        PendingIntent decline = NotificationPictures.parcelable(notification.extras, "android.declineIntent", PendingIntent.class);
        PendingIntent hangUp = NotificationPictures.parcelable(notification.extras, "android.hangUpIntent", PendingIntent.class);
        PendingIntent answer = NotificationPictures.parcelable(notification.extras, "android.answerIntent", PendingIntent.class);
        Set<PendingIntent> known = new HashSet<>();
        for (Notification.Action action : notification.actions == null ? new Notification.Action[0] : notification.actions) {
            PendingIntent intent = action.actionIntent;
            String role = "";
            if (intent != null) {
                known.add(intent);
                if (intent.equals(answer) || action.getSemanticAction() == Notification.Action.SEMANTIC_ACTION_CALL) role = "answer";
                if (intent.equals(decline) || intent.equals(hangUp)) role = "end";
            }
            buttons.add(new Button(action.title, intent, role, action.getRemoteInputs()));
        }
        if (decline != null && known.add(decline)) buttons.add(new Button("Decline", decline, "end", null));
        if (hangUp != null && known.add(hangUp)) buttons.add(new Button("Hang up", hangUp, "end", null));
        if (answer != null && known.add(answer)) buttons.add(new Button("Answer", answer, "answer", null));
        return buttons;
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
        PhoneLink.sendScreenshot(getApplicationContext(), token, ScreenshotNotification.captureTime(notification.when, posted.getPostTime()));
    }

    private static Icon pictureIconOf(Bundle extras) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return null;
        return NotificationPictures.parcelable(extras, Notification.EXTRA_PICTURE_ICON, Icon.class);
    }

    private static Bitmap pictureBitmapOf(Bundle extras) {
        return NotificationPictures.parcelable(extras, Notification.EXTRA_PICTURE, Bitmap.class);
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
        List<Button> buttons = buttonsOf(posted.getNotification());
        if (index < 0 || index >= buttons.size() || buttons.get(index).intent == null) return;
        Button button = buttons.get(index);
        try {
            if (hasReply && button.takesText()) {
                Intent intent = new Intent();
                Bundle results = new Bundle();
                for (RemoteInput input : button.inputs) results.putCharSequence(input.getResultKey(), reply);
                RemoteInput.addResultsToIntent(button.inputs, intent, results);
                button.intent.send(service, 0, intent);
            } else {
                button.intent.send();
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
                if (after > 0 && times.get(i) <= after) continue;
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
