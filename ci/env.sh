# Read by the other scripts: the Rust from setup.sh, if there is one.
if [ -d /opt/rustup ]; then
    export RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH="/opt/cargo/bin:$PATH"
fi
