package dev.lumen.screencast.remote;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import dev.lumen.screencast.Bridge;

/** Lumen's look in Android's own views, for the screens that control a PC. */
final class Look {

    static final int SURFACE = 0xFF171613;
    static final int RAISED = 0xFF201E1A;
    static final int HAIRLINE = 0xFF2E2B26;
    static final int TEXT = 0xFFF4F1EA;
    static final int MUTED = 0xFFABA69C;
    static final int AMBER = 0xFFEDB86F;
    static final int ON_AMBER = 0xFF2B1C08;

    private final Context context;

    /** What everything stands on: black in the AMOLED theme. */
    static int background() {
        return Bridge.amoled() ? 0xFF000000 : 0xFF0E0D0B;
    }

    Look(Context context) {
        this.context = context;
    }

    int dp(float points) {
        return Math.round(points * context.getResources().getDisplayMetrics().density);
    }

    LinearLayout row() {
        return new LinearLayout(context);
    }

    LinearLayout column() {
        LinearLayout column = new LinearLayout(context);
        column.setOrientation(LinearLayout.VERTICAL);
        return column;
    }

    static LinearLayout.LayoutParams wide() {
        return new LinearLayout.LayoutParams(0, -1, 1);
    }

    View gap() {
        View gap = new View(context);
        gap.setLayoutParams(new LinearLayout.LayoutParams(dp(8), 1));
        return gap;
    }

    TextView text(String text, float size, int color) {
        TextView view = new TextView(context);
        view.setText(text);
        view.setTextSize(size);
        view.setTextColor(color);
        return view;
    }

    TextView button(String label, String description, View.OnClickListener pressed) {
        TextView button = text(label, 15, TEXT);
        button.setGravity(Gravity.CENTER);
        button.setPadding(dp(16), 0, dp(16), 0);
        button.setSingleLine();
        button.setEllipsize(TextUtils.TruncateAt.END);
        button.setFocusable(true);
        button.setClickable(true);
        if (description != null) button.setContentDescription(description);
        button.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setClassName("android.widget.Button");
            }
        });
        if (pressed != null) button.setOnClickListener(pressed);
        light(button, false);
        return button;
    }

    /** Amber while something is on, else like every other button. */
    void light(TextView button, boolean on) {
        GradientDrawable shape = new GradientDrawable();
        shape.setCornerRadius(dp(15));
        shape.setColor(on ? AMBER : RAISED);
        if (!on) shape.setStroke(dp(1), HAIRLINE);
        button.setTextColor(on ? ON_AMBER : TEXT);
        button.setBackground(new RippleDrawable(ColorStateList.valueOf(0x30FFFFFF), shape, null));
    }
}
