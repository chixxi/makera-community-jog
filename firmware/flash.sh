#!/bin/zsh
# Build and flash.  ./flash.sh [--dev] [port]
set -e
cd "${0:a:h}"
. ~/export-esp.sh
feat=()
[[ "$1" == "--bench" ]] && { feat=(--features bench); shift }
[[ "$1" == "--dev" ]] && { feat=(--features devtools); shift }
found=(/dev/cu.usbmodem*(N))
port=${1:-$found[1]}
# Keep the builder's home folder (and user name) out of the binary's panic paths.
cargo build --release $feat --config "target.xtensa-esp32s3-espidf.rustflags=['--remap-path-prefix=$HOME=~']"
R=target/xtensa-esp32s3-espidf/release
ESPTOOL=${ESPTOOL:-$HOME/.platformio/penv/bin/esptool}
BOOT=$(ls -t $R/build/esp-idf-sys-*/out/build/bootloader/bootloader.bin | head -1)
python3 .embuild/espressif/esp-idf/v5.5.5/components/partition_table/gen_esp32part.py --flash-size 16MB -q partitions.csv $R/partitions.bin
$ESPTOOL --chip esp32s3 elf2image --flash-mode dio --flash-freq 80m --flash-size 16MB -o $R/knob.bin $R/the-knob >/dev/null
ls -l $R/knob.bin | awk '{printf "app %.2f MB\n", $5/1048576}'
if [[ -z "$port" ]]; then
  echo "No ESP32-S3 found. Flip the USB-C plug: one orientation is the S3 (usbmodem), the other the audio chip (usbserial)."
  exit 1
fi
$ESPTOOL --chip esp32s3 --port $port --baud 921600 --before default-reset --after hard-reset write-flash \
  --flash-mode dio --flash-freq 80m --flash-size 16MB 0x0 $BOOT 0x8000 $R/partitions.bin 0x20000 $R/knob.bin
