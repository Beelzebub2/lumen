package dev.lumen.screencast;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.util.SizeF;
import android.view.View;
import android.widget.RemoteViews;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Lumen's home screen widgets: the PC with a button for each thing to do with it, and two that are one button each.
 * They show what Glance holds and are drawn again whenever that changes. A placed widget is known by its class's
 * name, so these names stay.
 */
public final class Widgets {

    private static final String STOP_SHARING = "dev.lumen.screencast.STOP_SHARING";
    private static final String STOP_SOUND = "dev.lumen.screencast.STOP_SOUND";
    static final String STOP_RING = "dev.lumen.screencast.STOP_RING";

    private static final List<Kind> KINDS = List.of(new Pc(), new Share(), new Sound());

    private Widgets() {
    }

    /** Draws every placed widget again. */
    static void refresh(Context context) {
        AppWidgetManager manager = context.getSystemService(AppWidgetManager.class);
        // Some devices, such as TVs, have no widgets.
        if (manager == null) return;
        for (Kind kind : KINDS) {
            kind.onUpdate(context, manager, manager.getAppWidgetIds(new ComponentName(context, kind.getClass())));
        }
    }

    /** Asks the home screen to add a widget, by its number in Shortcut (ui/mod.rs). False when it can't be asked. */
    static boolean add(Context context, int shortcut) {
        AppWidgetManager manager = context.getSystemService(AppWidgetManager.class);
        ComponentName widget = new ComponentName(context, KINDS.get(shortcut - 1).getClass());
        return manager != null && manager.isRequestPinAppWidgetSupported() && manager.requestPinAppWidget(widget, null, null);
    }

    /** One kind of widget, drawn differently from certain sizes on. */
    private abstract static class Kind extends AppWidgetProvider {

        /** The sizes in dp from which the widget looks different, the smallest first. */
        private final SizeF[] sizes;

        Kind(SizeF... sizes) {
            this.sizes = sizes;
        }

        abstract RemoteViews draw(Context context, Glance now, SizeF size);

        @Override
        public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
            for (int id : ids) manager.updateAppWidget(id, views(context, manager, id));
        }

        @Override
        public void onAppWidgetOptionsChanged(Context context, AppWidgetManager manager, int id, Bundle options) {
            // From Android 12 on the home screen picks among the sizes itself.
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) manager.updateAppWidget(id, views(context, manager, id));
        }

        private RemoteViews views(Context context, AppWidgetManager manager, int id) {
            Glance now = Glance.now();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                Map<SizeF, RemoteViews> views = new HashMap<>();
                for (SizeF size : sizes) views.put(size, draw(context, now, size));
                return new RemoteViews(views);
            }
            // The size while the phone is upright.
            Bundle options = manager.getAppWidgetOptions(id);
            int width = options.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH);
            int height = options.getInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT);
            SizeF fits = sizes[0];
            for (SizeF size : sizes) {
                if (size.getWidth() <= width && size.getHeight() <= height) fits = size;
            }
            return draw(context, now, fits);
        }
    }

    /** The PC and how it is, with buttons to share the screen, play its sound and copy to it. */
    public static final class Pc extends Kind {

        private static final SizeF ROW = new SizeF(220, 40);
        private static final SizeF ICONS = new SizeF(220, 110);
        private static final SizeF LABELS = new SizeF(270, 136);

        public Pc() {
            super(ROW, ICONS, LABELS);
        }

        @Override
        RemoteViews draw(Context context, Glance now, SizeF size) {
            RemoteViews views = new RemoteViews(context.getPackageName(), size == ROW ? R.layout.widget_pc_row : R.layout.widget_pc);
            views.setTextViewText(R.id.title, now.title);
            views.setTextViewText(R.id.detail, now.detail);
            views.setTextColor(R.id.detail, context.getColor(now.live ? R.color.lumen_live : R.color.lumen_muted));
            views.setInt(R.id.pc, "setColorFilter", context.getColor(now.active ? R.color.lumen_accent : R.color.lumen_faint));
            views.setOnClickPendingIntent(android.R.id.background, PendingIntent.getActivity(context, 0,
                new Intent(context, LumenActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_IMMUTABLE));

            Look share = Look.share(now);
            share.on(context, views, R.id.share, R.id.share_icon, R.id.share_label, now.live ? R.string.widget_stop : R.string.widget_go_live);
            views.setInt(R.id.share, "setBackgroundResource", share.button);
            Look sound = Look.sound(now);
            sound.on(context, views, R.id.sound, R.id.sound_icon, R.id.sound_label,
                now.sound == Glance.PLAYING ? R.string.widget_stop_sound : R.string.widget_sound);
            views.setInt(R.id.sound, "setBackgroundResource", sound.button);
            views.setContentDescription(R.id.copy, context.getString(R.string.widget_copy));
            views.setOnClickPendingIntent(R.id.copy, TapActivity.pending(context, TapActivity.COPY));

            int labels = size == LABELS ? View.VISIBLE : View.GONE;
            for (int label : new int[] { R.id.share_label, R.id.sound_label, R.id.copy_label }) views.setViewVisibility(label, labels);
            return views;
        }
    }

    /** One button: starts and stops sharing the screen. */
    public static final class Share extends Button {
        @Override
        RemoteViews draw(Context context, Glance now, SizeF size) {
            return button(context, size, Look.share(now), now.live ? R.string.widget_stop : R.string.widget_go_live, now.sharing);
        }
    }

    /** One button: plays a linked PC's sound here, and stops it. */
    public static final class Sound extends Button {
        @Override
        RemoteViews draw(Context context, Glance now, SizeF size) {
            return button(context, size, Look.sound(now), now.sound == Glance.PLAYING ? R.string.widget_stop_sound : R.string.widget_sound,
                now.soundDetail);
        }
    }

    /** A widget that is a button as a whole: an icon over its name, or next to its name and what it does now. */
    private abstract static class Button extends Kind {

        private static final SizeF SMALL = new SizeF(40, 40);
        private static final SizeF WIDE = new SizeF(130, 40);

        Button() {
            super(SMALL, WIDE);
        }

        static RemoteViews button(Context context, SizeF size, Look look, int title, String detail) {
            RemoteViews views = new RemoteViews(context.getPackageName(), size == WIDE ? R.layout.widget_button_wide : R.layout.widget_button);
            look.on(context, views, android.R.id.background, R.id.icon, R.id.title, title);
            views.setInt(android.R.id.background, "setBackgroundResource", look.widget);
            views.setTextViewText(R.id.detail, detail);
            views.setTextColor(R.id.detail, context.getColor(look.detail));
            views.setContentDescription(android.R.id.background, context.getString(title) + ". " + detail);
            return views;
        }
    }

    /** How a button looks, and what a tap on it does. */
    private enum Look {
        GO_LIVE(R.drawable.ic_share_screen, R.color.lumen_text, R.color.lumen_muted, R.drawable.widget_button, R.drawable.widget_background),
        STOP_SHARING(R.drawable.ic_stop, R.color.lumen_on_danger, R.color.lumen_on_danger, R.drawable.widget_button_live, R.drawable.widget_background_live),
        PLAY(R.drawable.ic_speaker, R.color.lumen_text, R.color.lumen_muted, R.drawable.widget_button, R.drawable.widget_background),
        /** Still answers a tap, with why there is nothing to play. */
        NO_SOUND(R.drawable.ic_speaker, R.color.lumen_faint, R.color.lumen_faint, R.drawable.widget_button, R.drawable.widget_background),
        STOP_SOUND(R.drawable.ic_speaker, R.color.lumen_on_accent, R.color.lumen_on_accent, R.drawable.widget_button_on, R.drawable.widget_background_on);

        final int icon;
        final int color;
        final int detail;
        /** The background as one of several buttons, and as a widget of its own. */
        final int button;
        final int widget;

        Look(int icon, int color, int detail, int button, int widget) {
            this.icon = icon;
            this.color = color;
            this.detail = detail;
            this.button = button;
            this.widget = widget;
        }

        static Look share(Glance now) {
            return now.live ? STOP_SHARING : GO_LIVE;
        }

        static Look sound(Glance now) {
            return now.sound == Glance.PLAYING ? STOP_SOUND : now.sound == Glance.READY ? PLAY : NO_SOUND;
        }

        void on(Context context, RemoteViews views, int button, int icon, int label, int name) {
            views.setImageViewResource(icon, this.icon);
            views.setInt(icon, "setColorFilter", context.getColor(color));
            views.setTextViewText(label, context.getString(name));
            views.setTextColor(label, context.getColor(color));
            views.setContentDescription(button, context.getString(name));
            views.setOnClickPendingIntent(button, switch (this) {
                case GO_LIVE -> TapActivity.pending(context, TapActivity.SHARE);
                case PLAY, NO_SOUND -> TapActivity.pending(context, TapActivity.PLAY);
                case STOP_SHARING -> stop(context, Widgets.STOP_SHARING);
                case STOP_SOUND -> stop(context, Widgets.STOP_SOUND);
            });
        }

        private static PendingIntent stop(Context context, String what) {
            return PendingIntent.getBroadcast(context, 0, new Intent(context, Stop.class).setAction(what), PendingIntent.FLAG_IMMUTABLE);
        }
    }

    /** Taps that stop something. Unlike those that start something they need no activity. */
    public static final class Stop extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (STOP_SHARING.equals(intent.getAction())) ShareService.stop();
            if (STOP_SOUND.equals(intent.getAction())) Bridge.speakerStopped();
            if (STOP_RING.equals(intent.getAction())) PhoneLink.ring(false);
        }
    }
}
