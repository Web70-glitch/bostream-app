# Les classes de l'application sont appelées depuis le Rust, par leur nom (JNI) : R8 ne les voit pas.
-keep class app.bostream.** { *; }
# Les bibliothèques d'affichage et de lecture apportent leurs propres règles ; OkHttp signale des classes facultatives.
-dontwarn okhttp3.internal.platform.**
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**
