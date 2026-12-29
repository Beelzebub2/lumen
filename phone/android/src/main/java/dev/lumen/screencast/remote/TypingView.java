package dev.lumen.screencast.remote;

import android.content.Context;
import android.text.InputType;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

/** A view that the phone's keyboard writes into, for a PC. */
abstract class TypingView extends View {

    private final Typed.Keys keys;
    private final Typed typed;

    TypingView(Context context, Typed.Keys keys) {
        super(context);
        this.keys = keys;
        this.typed = new Typed(keys);
        setFocusable(true);
        setFocusableInTouchMode(true);
    }

    /** Shows the phone's keyboard without toggling an already-open one closed. */
    void keyboard() {
        requestFocus();
        InputMethodManager keyboard = getContext().getSystemService(InputMethodManager.class);
        if (keyboard != null) keyboard.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT);
    }

    void hideKeyboard() {
        getContext().getSystemService(InputMethodManager.class).hideSoftInputFromWindow(getWindowToken(), 0);
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return true;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo about) {
        about.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        // The keyboard learns nothing from what is typed on a PC, which may be a password.
        about.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            | EditorInfo.IME_ACTION_NONE;
        typed.finish();
        return new BaseInputConnection(this, false) {
            @Override
            public boolean setComposingText(CharSequence text, int cursor) {
                typed.compose(text == null ? "" : text);
                return true;
            }

            @Override
            public boolean commitText(CharSequence text, int cursor) {
                typed.commit(text == null ? "" : text);
                return true;
            }

            @Override
            public boolean finishComposingText() {
                typed.finish();
                return true;
            }

            @Override
            public boolean deleteSurroundingText(int before, int after) {
                int back = Math.max(0, Math.min(64, before));
                int forward = Math.max(0, Math.min(64, after));
                typed.delete(back);
                for (int left = forward; left > 0; left--) keys.key("delete");
                return true;
            }

            @Override
            public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                return deleteSurroundingText(before, after);
            }

            @Override
            public boolean performEditorAction(int action) {
                keys.key("enter");
                return true;
            }
        };
    }
}
