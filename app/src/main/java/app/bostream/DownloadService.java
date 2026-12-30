package app.bostream;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;

/**
 * Tant que ce service tourne, Android laisse l'application télécharger écran éteint ou en arrière-plan. Il ne
 * télécharge rien lui-même : c'est le Rust, ici on ne fait que le montrer. Tout se passe sur le fil principal.
 */
public class DownloadService extends Service {
    private static final String CHANNEL = "telechargements";
    private static DownloadService running;
    /** Sans lui, le téléphone s’endort écran éteint et le téléchargement attend son réveil. */
    private PowerManager.WakeLock awake;
    private static boolean starting;
    /** Le dernier état demandé : « 42\\nTitre », ou vide quand tout est fini. */
    private static String state = "";

    static void show(Context context, String next) {
        state = next;
        if (running != null) {
            if (next.isEmpty()) {
                running.stopForeground(STOP_FOREGROUND_REMOVE);
                running.stopSelf();
                running = null;
            } else {
                running.stayAwake();
                running.getSystemService(NotificationManager.class).notify(1, running.notification());
            }
        } else if (!starting && !next.isEmpty()) {
            // Démarré une seule fois ; l'arrêter avant qu'il ait paru planterait, il s'arrête donc lui-même.
            try {
                context.startForegroundService(new Intent(context, DownloadService.class));
                starting = true;
            } catch (RuntimeException e) {
                // Android le refuse depuis l'arrière-plan : le téléchargement continue tant qu'il peut.
                android.util.Log.w("bostream", "service de téléchargement refusé : " + e.getMessage());
            }
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        getSystemService(NotificationManager.class)
                .createNotificationChannel(new NotificationChannel(CHANNEL, "Téléchargements", NotificationManager.IMPORTANCE_LOW));
        starting = false;
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        else startForeground(1, notification());
        running = this;
        stayAwake();
        if (state.isEmpty()) show(this, state);
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        if (running == this) running = null;
        if (awake != null && awake.isHeld()) awake.release();
        super.onDestroy();
    }

    /** Renouvelé à chaque avancée : si plus rien ne bouge pendant dix minutes, le téléphone peut dormir. */
    private void stayAwake() {
        if (awake == null) {
            awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "bostream:telechargement");
            awake.setReferenceCounted(false);
        }
        awake.acquire(10 * 60 * 1000);
    }

    private Notification notification() {
        int cut = state.indexOf('\n');
        int percent = cut < 0 ? 0 : Integer.parseInt(state.substring(0, cut));
        return new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentTitle(cut < 0 ? "Bostream" : state.substring(cut + 1))
                .setContentText("Téléchargement · " + percent + " %")
                .setProgress(100, percent, percent <= 0)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setContentIntent(PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_IMMUTABLE))
                .build();
    }
}
