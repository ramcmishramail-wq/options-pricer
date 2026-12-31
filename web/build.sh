#!/bin/sh
# Compiles the library for the browser and puts it beside the page, along with
# the sample files.
set -e
cd "$(dirname "$0")/.."
rustup target add wasm32-unknown-unknown
cargo build --package options-pricer-web --profile web --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/web/options_pricer_web.wasm web/options_pricer.wasm
cp data/sample_chain.csv data/sample_table*.csv data/sample_book.csv web/
