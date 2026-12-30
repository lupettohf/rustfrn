// Runs in the sound thread of the browser and passes on what the microphone hears.
registerProcessor('mic', class extends AudioWorkletProcessor {
  constructor() {
    super();
    // 8 pieces of 128, so that the page need not wake up for each.
    this.all = new Float32Array(1024);
    this.at = 0;
  }
  process([[sound]]) {
    if (!sound) return true;
    this.all.set(sound, this.at);
    this.at += sound.length;
    if (this.at >= this.all.length) {
      this.port.postMessage(this.all);
      this.at = 0;
    }
    return true;
  }
});
