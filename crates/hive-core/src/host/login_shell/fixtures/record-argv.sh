#!/bin/sh
set -e
printf '%s\0' "$@" > argv
pwd -P > pwd
