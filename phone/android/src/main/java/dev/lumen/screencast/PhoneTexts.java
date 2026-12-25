package dev.lumen.screencast;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.database.ContentObserver;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.ContactsContract;
import android.telephony.SmsManager;
import android.util.Log;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** The phone's text messages, for linked PCs. Called by Rust on its own threads; answers as PhoneFiles does. */
final class PhoneTexts {

    private static final String TAG = "LumenTexts";
    private static final Uri ALL = Uri.parse("content://mms-sms/");
    private static final Uri THREADS = Uri.parse("content://mms-sms/conversations?simple=true");
    private static final Uri ADDRESSES = Uri.parse("content://mms-sms/canonical-addresses");
    private static final Uri SMS = Uri.parse("content://sms");
    private static final Uri MMS = Uri.parse("content://mms");
    private static final int DRAFT = 3;
    /** How much of the latest text goes in the list. */
    private static final int SNIPPET = 160;
    /** One change is reported by Android several times. */
    private static final long SETTLE_MS = 400;
    private static final long SENDING_FOR_S = 20;

    private static final Handler main = new Handler(Looper.getMainLooper());
    private static final Runnable changed = Bridge::textsChanged;
    private static ContentObserver observer;
    private static final AtomicInteger nextSend = new AtomicInteger();

    private PhoneTexts() {
    }

    /** Tells Rust when a text comes, goes or is read, or no longer. */
    static void watch(Context context, boolean on) {
        main.post(() -> {
            boolean wanted = on && PhoneFiles.allowed(context, "texts");
            if (wanted == (observer != null)) return;
            if (!wanted) {
                context.getContentResolver().unregisterContentObserver(observer);
                observer = null;
                main.removeCallbacks(changed);
                return;
            }
            observer = new ContentObserver(main) {
                @Override
                public void onChange(boolean self) {
                    main.removeCallbacks(changed);
                    main.postDelayed(changed, SETTLE_MS);
                }
            };
            try {
                context.getContentResolver().registerContentObserver(ALL, true, observer);
            } catch (RuntimeException e) {
                Log.w(TAG, "Could not watch the texts", e);
                observer = null;
            }
        });
    }

    /** Who is behind a number, from the phone's contacts, kept for one question. */
    private static final class Names {
        private final Context context;
        private final boolean allowed;
        private final Map<String, String> known = new HashMap<>();

        Names(Context context) {
            this.context = context;
            allowed = PhoneFiles.has(context, android.Manifest.permission.READ_CONTACTS);
        }

        String of(String number) {
            if (!allowed || number == null || number.isEmpty()) return "";
            String name = known.get(number);
            if (name == null) {
                name = name(context, number);
                known.put(number, name);
            }
            return name;
        }

        JSONObject person(String number) throws JSONException {
            return new JSONObject().put("name", of(number)).put("number", number == null ? "" : number);
        }
    }

    /** The name in the contacts, or "". */
    static String name(Context context, String number) {
        if (number == null || number.isEmpty() || !PhoneFiles.has(context, android.Manifest.permission.READ_CONTACTS)) return "";
        Uri lookup = Uri.withAppendedPath(ContactsContract.PhoneLookup.CONTENT_FILTER_URI, Uri.encode(number));
        try (Cursor found = context.getContentResolver().query(lookup, new String[] { ContactsContract.PhoneLookup.DISPLAY_NAME }, null, null, null)) {
            if (found != null && found.moveToFirst() && !found.isNull(0)) return found.getString(0);
        } catch (RuntimeException e) {
            Log.w(TAG, "No contact", e);
        }
        return "";
    }

    static String conversations(Context context, String count) {
        if (!PhoneFiles.allowed(context, "texts")) return PhoneFiles.no("not-allowed", null);
        try {
            int most = Integer.parseInt(count);
            JSONArray list;
            try {
                list = threads(context, most);
            } catch (RuntimeException e) {
                // Not every maker's phone knows this list. The texts themselves are always there.
                Log.w(TAG, "No list of conversations", e);
                list = threadsFromTexts(context, most);
            }
            return new JSONObject().put("conversations", list).toString();
        } catch (Exception e) {
            return PhoneFiles.failed(e);
        }
    }

    private static JSONArray threads(Context context, int most) throws JSONException {
        ContentResolver resolver = context.getContentResolver();
        Map<String, String> addresses = new HashMap<>();
        try (Cursor found = resolver.query(ADDRESSES, new String[] { "_id", "address" }, null, null, null)) {
            while (found != null && found.moveToNext()) addresses.put(found.getString(0), found.getString(1));
        }
        Names names = new Names(context);
        JSONArray list = new JSONArray();
        String[] columns = { "_id", "date", "message_count", "recipient_ids", "snippet", "read" };
        try (Cursor found = resolver.query(THREADS, columns, null, null, "date DESC")) {
            if (found == null) throw new IllegalStateException("no list");
            while (found.moveToNext() && list.length() < most) {
                if (found.getInt(2) == 0) continue;
                JSONArray people = new JSONArray();
                String recipients = found.getString(3);
                for (String id : recipients == null ? new String[0] : recipients.trim().split(" ")) {
                    String address = addresses.get(id);
                    if (address != null) people.put(names.person(address));
                }
                String thread = found.getString(0);
                String snippet = found.getString(4);
                // A picture message has a subject here, badly encoded, or nothing.
                if (snippet == null || snippet.isEmpty() || snippet.indexOf('\ufffd') >= 0) snippet = latest(context, thread);
                list.put(conversation(thread, people, snippet, found.getLong(1), found.getInt(5) == 0 && !answered(resolver, thread)));
            }
        }
        return list;
    }

    /** The latest text went from here. Lumen may not mark texts as read, so one that is answered from a PC stays unread to Android. */
    private static boolean answered(ContentResolver resolver, String thread) {
        try (Cursor found = resolver.query(SMS, new String[] { "type" }, "thread_id = ? AND type != " + DRAFT, new String[] { thread }, "date DESC LIMIT 1")) {
            return found != null && found.moveToFirst() && found.getInt(0) != 1;
        }
    }

    private static JSONArray threadsFromTexts(Context context, int most) throws JSONException {
        Names names = new Names(context);
        JSONArray list = new JSONArray();
        Set<String> seen = new HashSet<>();
        String[] columns = { "thread_id", "address", "body", "date", "read", "type" };
        try (Cursor found = context.getContentResolver().query(SMS, columns, "type != " + DRAFT, null, "date DESC")) {
            while (found != null && found.moveToNext() && list.length() < most) {
                if (!seen.add(found.getString(0))) continue;
                boolean unread = found.getInt(4) == 0 && found.getInt(5) == 1;
                JSONArray people = new JSONArray().put(names.person(found.getString(1)));
                list.put(conversation(found.getString(0), people, found.getString(2), found.getLong(3), unread));
            }
        }
        return list;
    }

    private static JSONObject conversation(String id, JSONArray people, String latest, long time, boolean unread) throws JSONException {
        String text = latest == null ? "" : latest.trim();
        if (text.length() > SNIPPET) text = text.substring(0, text.offsetByCodePoints(0, text.codePointCount(0, SNIPPET)));
        return new JSONObject().put("id", id).put("people", people).put("latest", text).put("time", Math.max(0, time)).put("unread", unread);
    }

    private static String latest(Context context, String thread) {
        try {
            JSONArray texts = new JSONObject(texts(context, thread, "", "1")).getJSONArray("texts");
            return texts.length() == 0 ? "" : texts.getJSONObject(texts.length() - 1).getString("text");
        } catch (JSONException e) {
            return "";
        }
    }

    /** One message, SMS or MMS, before its contents are read. */
    private static final class Found {
        final boolean mms;
        final String id;
        final long time;
        final int box;
        final String body;
        final String address;

        Found(boolean mms, String id, long time, int box, String body, String address) {
            this.mms = mms;
            this.id = id;
            this.time = time;
            this.box = box;
            this.body = body;
            this.address = address;
        }
    }

    /** The latest texts of a conversation, or those before a time, the oldest first: {"texts", "more"}. */
    static String texts(Context context, String thread, String before, String count) {
        if (!PhoneFiles.allowed(context, "texts")) return PhoneFiles.no("not-allowed", null);
        try {
            int most = Integer.parseInt(count);
            long end = before.isEmpty() ? Long.MAX_VALUE : Long.parseLong(before);
            List<Found> all = new ArrayList<>();
            ContentResolver resolver = context.getContentResolver();
            String[] sms = { "_id", "date", "type", "body", "address" };
            try (Cursor found = resolver.query(SMS, sms, "thread_id = ? AND date < ? AND type != " + DRAFT,
                    new String[] { thread, Long.toString(end) }, "date DESC")) {
                for (int kept = 0; found != null && kept <= most && found.moveToNext(); kept++) {
                    all.add(new Found(false, found.getString(0), found.getLong(1), found.getInt(2), found.getString(3), found.getString(4)));
                }
            }
            // MMS are kept by the second. 130 is only a note that one waits at the operator.
            long seconds = end == Long.MAX_VALUE ? end : (end + 999) / 1000;
            try (Cursor found = resolver.query(MMS, new String[] { "_id", "date", "msg_box" },
                    "thread_id = ? AND date < ? AND msg_box != " + DRAFT + " AND m_type != 130", new String[] { thread, Long.toString(seconds) }, "date DESC")) {
                for (int kept = 0; found != null && kept <= most && found.moveToNext(); kept++) {
                    all.add(new Found(true, found.getString(0), found.getLong(1) * 1000, found.getInt(2), null, null));
                }
            } catch (RuntimeException e) {
                Log.w(TAG, "No picture messages", e);
            }
            all.sort((a, b) -> Long.compare(b.time, a.time));
            boolean more = all.size() > most;
            Names names = new Names(context);
            JSONArray texts = new JSONArray();
            for (int index = Math.min(all.size(), most) - 1; index >= 0; index--) texts.put(text(context, names, all.get(index)));
            return new JSONObject().put("texts", texts).put("more", more).toString();
        } catch (Exception e) {
            return PhoneFiles.failed(e);
        }
    }

    private static JSONObject text(Context context, Names names, Found found) throws JSONException {
        boolean mine = found.box != 1;
        String body = found.body == null ? "" : found.body;
        String from = found.address;
        int attached = 0;
        if (found.mms) {
            StringBuilder written = new StringBuilder();
            try (Cursor parts = context.getContentResolver().query(Uri.parse("content://mms/part"), new String[] { "ct", "text" }, "mid = ?",
                    new String[] { found.id }, null)) {
                while (parts != null && parts.moveToNext()) {
                    String type = parts.getString(0);
                    if ("text/plain".equals(type)) {
                        if (written.length() > 0) written.append('\n');
                        if (!parts.isNull(1)) written.append(parts.getString(1));
                    } else if (!"application/smil".equals(type)) {
                        attached++;
                    }
                }
            } catch (RuntimeException e) {
                Log.w(TAG, "No parts", e);
            }
            body = written.toString();
            from = mine ? null : sender(context, found.id);
        }
        JSONObject text = new JSONObject()
            .put("id", (found.mms ? "m" : "s") + found.id)
            .put("mine", mine)
            .put("text", body)
            .put("time", Math.max(0, found.time))
            .put("state", found.box == 5 ? "failed" : found.box == 4 || found.box == 6 ? "on-its-way" : "done");
        if (attached > 0) text.put("attached", attached);
        if (!mine && from != null) {
            String name = names.of(from);
            text.put("from", name.isEmpty() ? from : name);
        }
        return text;
    }

    /** Who sent an MMS. 137 marks the sender among its addresses. */
    private static String sender(Context context, String id) {
        try (Cursor found = context.getContentResolver().query(Uri.parse("content://mms/" + id + "/addr"), new String[] { "address" }, "type = 137", null, null)) {
            if (found != null && found.moveToFirst()) return found.getString(0);
        } catch (RuntimeException e) {
            Log.w(TAG, "No sender", e);
        }
        return null;
    }

    /** Sends a text and waits until it left the phone, or a while. Android adds it to the phone's messages. */
    static String send(Context context, String to, String text) {
        if (!PhoneFiles.allowed(context, "texts")) return PhoneFiles.no("not-allowed", null);
        String action = context.getPackageName() + ".SENT." + nextSend.incrementAndGet();
        AtomicInteger problem = new AtomicInteger(Activity.RESULT_OK);
        BroadcastReceiver receiver = null;
        try {
            SmsManager sms = Build.VERSION.SDK_INT >= 31 ? context.getSystemService(SmsManager.class) : SmsManager.getDefault();
            if (sms == null) return PhoneFiles.no("failed", "this phone sends no texts");
            ArrayList<String> parts = sms.divideMessage(text);
            CountDownLatch left = new CountDownLatch(parts.size());
            receiver = new BroadcastReceiver() {
                @Override
                public void onReceive(Context ignored, Intent intent) {
                    if (getResultCode() != Activity.RESULT_OK) problem.set(getResultCode());
                    left.countDown();
                }
            };
            IntentFilter filter = new IntentFilter(action);
            if (Build.VERSION.SDK_INT >= 33) {
                context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED);
            } else {
                context.registerReceiver(receiver, filter);
            }
            ArrayList<PendingIntent> sent = new ArrayList<>();
            for (int part = 0; part < parts.size(); part++) {
                Intent intent = new Intent(action).setPackage(context.getPackageName());
                sent.add(PendingIntent.getBroadcast(context, part, intent, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_ONE_SHOT));
            }
            sms.sendMultipartTextMessage(to, null, parts, sent, null);
            // Without an answer by then it is still in Android's hands, and shows as on its way.
            boolean ignored = left.await(SENDING_FOR_S, TimeUnit.SECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (Exception e) {
            return PhoneFiles.failed(e);
        } finally {
            if (receiver != null) context.unregisterReceiver(receiver);
        }
        switch (problem.get()) {
            case Activity.RESULT_OK:
                return "{}";
            case SmsManager.RESULT_ERROR_NO_SERVICE:
                return PhoneFiles.no("failed", "it has no mobile signal");
            case SmsManager.RESULT_ERROR_RADIO_OFF:
                return PhoneFiles.no("failed", "it is in airplane mode");
            default:
                return PhoneFiles.no("failed", "Android didn't send the text (" + problem.get() + ")");
        }
    }

    /** People in the contacts with this in their name or number: {"people"}. */
    static String people(Context context, String search) {
        if (!PhoneFiles.has(context, android.Manifest.permission.READ_CONTACTS)) return PhoneFiles.no("not-allowed", null);
        JSONArray people = new JSONArray();
        if (search.trim().isEmpty()) return "{\"people\":[]}";
        Uri filter = Uri.withAppendedPath(ContactsContract.CommonDataKinds.Phone.CONTENT_FILTER_URI, Uri.encode(search.trim()));
        String[] columns = { ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME, ContactsContract.CommonDataKinds.Phone.NUMBER };
        Set<String> seen = new HashSet<>();
        try (Cursor found = context.getContentResolver().query(filter, columns, null, null, ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME)) {
            while (found != null && found.moveToNext() && people.length() < 20) {
                String number = found.getString(1);
                if (number == null || !seen.add(number.replaceAll("[^0-9+]", ""))) continue;
                people.put(new JSONObject().put("name", found.isNull(0) ? "" : found.getString(0)).put("number", number));
            }
            return new JSONObject().put("people", people).toString();
        } catch (Exception e) {
            return PhoneFiles.failed(e);
        }
    }
}
