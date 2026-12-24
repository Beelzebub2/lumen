package dev.lumen.screencast;

import android.annotation.SuppressLint;
import android.app.StatusBarManager;
import android.content.ComponentName;
import android.content.Context;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.service.quicksettings.Tile;
import android.service.quicksettings.TileService;
import android.widget.Toast;

/** Lumen in Quick Settings: goes live and stops, over whatever app is open. Holding it opens Lumen. */
public class ShareTile extends TileService {

    /** The tile while its panel is open; used on the main thread only. */
    private static ShareTile shown;

    /** Asks the person to add the tile, with Lumen in front. From Android 13 on. */
    static void add(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return;
        context.getSystemService(StatusBarManager.class).requestAddTileService(
            new ComponentName(context, ShareTile.class),
            context.getString(R.string.app_name),
            Icon.createWithResource(context, R.drawable.ic_stat_lumen),
            context.getMainExecutor(),
            result -> {
                if (result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED) {
                    Toast.makeText(context, R.string.tile_already_added, Toast.LENGTH_LONG).show();
                }
            });
    }

    /** Shows what Glance holds now, if the panel is open. */
    static void refresh() {
        if (shown != null) shown.show();
    }

    @Override
    public void onStartListening() {
        shown = this;
        show();
    }

    @Override
    public void onStopListening() {
        if (shown == this) shown = null;
    }

    @Override
    public void onDestroy() {
        if (shown == this) shown = null;
        super.onDestroy();
    }

    @Override
    @SuppressLint("StartActivityAndCollapseDeprecated")
    @SuppressWarnings("deprecation")
    public void onClick() {
        if (Glance.now().live) {
            ShareService.stop();
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startActivityAndCollapse(TapActivity.pending(this, TapActivity.SHARE));
        } else {
            startActivityAndCollapse(TapActivity.intent(this, TapActivity.SHARE));
        }
    }

    private void show() {
        Tile tile = getQsTile();
        if (tile == null) return;
        Glance now = Glance.now();
        String state;
        if (!now.live) {
            state = getString(R.string.widget_go_live);
        } else if (now.viewers == 0) {
            state = getString(R.string.tile_live);
        } else {
            state = getResources().getQuantityString(R.plurals.tile_watching, now.viewers, now.viewers);
        }
        tile.setState(now.live ? Tile.STATE_ACTIVE : Tile.STATE_INACTIVE);
        tile.setLabel(getString(R.string.app_name));
        tile.setSubtitle(state);
        tile.setContentDescription(getString(R.string.app_name) + ", " + state);
        tile.updateTile();
    }
}
