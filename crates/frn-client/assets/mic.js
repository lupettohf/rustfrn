// Runs in the sound thread of the browser and passes on what the microphone hears.
registerProcessor('mic', class extends AudioWorkletProcessor {
  process([[sound]]) {
    if (sound) this.port.postMessage(sound.slice());
    return true;
  }
});
