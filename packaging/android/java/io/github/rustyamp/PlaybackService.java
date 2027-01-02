// RustyAmp's only Java code: a media-playback foreground service, so Android keeps playing
// music with the screen off or the app in the background. librustyamp.so starts it (with the
// track title as the "title" extra) while something is playing and stops it otherwise. It
// does no work itself; it only holds the notification that keeps the process in the foreground.
package io.github.rustyamp;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

public final class PlaybackService extends Service {
    private static final String CHANNEL = "playback";
    private static final int ID = 1;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW));
        String title = intent != null ? intent.getStringExtra("title") : null;
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        PendingIntent tap = PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification n = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(getApplicationInfo().icon)
                .setContentTitle(title != null && !title.isEmpty() ? title : "RustyAmp")
                .setContentText("Playing")
                .setContentIntent(tap)
                .setOngoing(true)
                .setCategory(Notification.CATEGORY_TRANSPORT)
                .build();
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        } else {
            startForeground(ID, n);
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        // Swiping RustyAmp away from Recents stops playback, as before.
        stopSelf();
    }
}
