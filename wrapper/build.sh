#!/bin/bash

set -e
cd "$(dirname "$0")"

# The wrapper has to run on Java 8. JAVA_HOME picks the JDK, which can be newer as long as it can
# still build for 8.
JAVAC="${JAVA_HOME:+$JAVA_HOME/bin/}javac"
JAR="${JAVA_HOME:+$JAVA_HOME/bin/}jar"

RELEASE="--release 8"
if [[ "$("$JAVAC" -version 2>&1)" == *"javac 1.8."* ]]; then
    RELEASE=""
fi

rm -f com/moulberry/pandora/*.class
"$JAVAC" $RELEASE com/moulberry/pandora/*.java
"$JAR" cvfm LaunchWrapper.jar manifest.txt com/moulberry/pandora/*.class
