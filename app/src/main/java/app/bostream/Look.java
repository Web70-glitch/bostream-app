package app.bostream;

import android.content.Context;
import android.content.SharedPreferences;

/** La façon dont chacun aime son lecteur : gardée sur le téléphone, d'une vidéo à l'autre. */
final class Look {
    static final int[] ACCENTS = {0xFFF5B942, 0xFF8C99FF, 0xFFFF8E7A, 0xFF6FDCC0};
    static final String[] ACCENT_NAMES = {"Ambre", "Lavande", "Corail", "Menthe"};
    static final float[] SIZES = {15, 19, 24, 30};
    static final String[] SIZE_NAMES = {"Petits", "Moyens", "Grands", "Énormes"};
    static final String[] COLOR_NAMES = {"Blanc", "Jaune", "Couleur"};
    static final String[] BACK_NAMES = {"Ombre", "Encadrés", "Rien"};
    static final String[] PLACE_NAMES = {"En bas", "Plus haut"};
    static final int[] STEPS = {5, 10, 15, 30};
    static final float[] SPEEDS = {0.75f, 1f, 1.25f, 1.5f, 2f};
    static final String[] SPEED_NAMES = {"0,75×", "1×", "1,25×", "1,5×", "2×"};

    private final SharedPreferences store;

    Look(Context context) {
        store = context.getSharedPreferences("lecteur", Context.MODE_PRIVATE);
    }

    int get(String name, int fallback) {
        return store.getInt(name, fallback);
    }

    boolean flag(String name, boolean fallback) {
        return store.getBoolean(name, fallback);
    }

    void set(String name, int value) {
        store.edit().putInt(name, value).apply();
    }

    void set(String name, boolean value) {
        store.edit().putBoolean(name, value).apply();
    }

    private static int within(int i, int length) {
        return i < 0 || i >= length ? 0 : i;
    }

    int accent() {
        return ACCENTS[within(get("accent", 0), ACCENTS.length)];
    }

    float subtitleSize() {
        return SIZES[within(get("size", 1), SIZES.length)];
    }

    int step() {
        return STEPS[within(get("step", 1), STEPS.length)];
    }

    float speed() {
        return SPEEDS[within(get("speed", 1), SPEEDS.length)];
    }
}
