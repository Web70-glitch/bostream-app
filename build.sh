#!/bin/sh
# Construit l'application : « sh build.sh » (essai, émulateur x86_64) ou « sh build.sh release » (téléphone, arm64).
# Il faut ANDROID_HOME, ANDROID_NDK_HOME et JAVA_HOME. Le reste de la ligne va à Gradle (-Psigning=…, -Pserver=…).
set -e
cd "$(dirname "$0")"
: "${ANDROID_HOME:?Indique ANDROID_HOME (le SDK Android)}"
: "${ANDROID_NDK_HOME:?Indique ANDROID_NDK_HOME (le NDK)}"
export ANDROID_JAR="${ANDROID_JAR:-$ANDROID_HOME/platforms/android-36/android.jar}"
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) gradlew=./gradlew.bat ;; *) gradlew="sh ./gradlew" ;; esac
mode="$1"
[ $# -gt 0 ] && shift
rm -rf app/src/main/jniLibs
if [ "$mode" = release ]; then
  (cd rust && cargo ndk -t arm64-v8a --platform 26 -o ../app/src/main/jniLibs build --release)
  $gradlew assembleRelease -q --console=plain "$@"
  ls -l app/build/outputs/apk/release/*.apk
else
  (cd rust && cargo ndk -t x86_64 --platform 26 -o ../app/src/main/jniLibs build --profile emu)
  $gradlew assembleDebug -q --console=plain "$@"
  ls -l app/build/outputs/apk/debug/*.apk
fi
