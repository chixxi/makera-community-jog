#!/bin/zsh
# sheet.sh name shot... (8 shots → contact sheet)
n=$1; shift; a=(); f=""; i=0
for x in "$@"; do a+=(-i out/$x.png); f="$f[$i]"; i=$((i+1)); done
ffmpeg -loglevel error -y "${a[@]}" -filter_complex "${f}xstack=inputs=${i}:grid=4x2:fill=black" out/_$n.png
