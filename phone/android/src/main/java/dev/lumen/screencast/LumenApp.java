package dev.lumen.screencast;

import android.app.Application;

/** Starts Lumen's core before any activity or service of the app runs. */
public class LumenApp extends Application {
    @Override
    public void onCreate() {
        super.onCreate();
        Bridge.init(this);
    }
}
