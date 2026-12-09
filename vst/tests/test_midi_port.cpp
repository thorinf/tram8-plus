#include "../../protocol/tram8_sysex.h"
#include "cids.h"
#include "processor.h"
#include "public.sdk/source/vst/hosting/eventlist.h"
#include "public.sdk/source/vst/hosting/hostclasses.h"
#include "public.sdk/source/vst/hosting/parameterchanges.h"

#include <cassert>
#include <cstdio>
#include <vector>

using namespace Steinberg;
using namespace Steinberg::Vst;

struct SentPacket {
  MIDIEndpointRef destination;
  std::vector<uint8_t> bytes;
};
static std::vector<SentPacket> sent;

// Replace CoreMIDI entry points so this test never sends to attached hardware.
OSStatus MIDIClientCreate(CFStringRef, MIDINotifyProc, void*, MIDIClientRef* client) {
  *client = 1;
  return noErr;
}
OSStatus MIDIOutputPortCreate(MIDIClientRef, CFStringRef, MIDIPortRef* port) {
  *port = 2;
  return noErr;
}
ItemCount MIDIGetNumberOfDestinations() {
  return 2;
}
MIDIEndpointRef MIDIGetDestination(ItemCount index) {
  return 10 + index;
}
OSStatus MIDIObjectGetStringProperty(MIDIObjectRef, CFStringRef, CFStringRef* name) {
  *name = nullptr;
  return noErr;
}
OSStatus MIDIPortDispose(MIDIPortRef) {
  return noErr;
}
OSStatus MIDIClientDispose(MIDIClientRef) {
  return noErr;
}
OSStatus MIDISend(MIDIPortRef, MIDIEndpointRef destination, const MIDIPacketList* packets) {
  const MIDIPacket* packet = &packets->packet[0];
  for (UInt32 i = 0; i < packets->numPackets; ++i) {
    sent.push_back({destination, {packet->data, packet->data + packet->length}});
    packet = MIDIPacketNext(packet);
  }
  return noErr;
}

int main() {
  HostApplication host;
  tram8::Processor processor;
  assert(processor.initialize(&host) == kResultOk);
  sent.clear();

  HostMessage select;
  select.setMessageID("SetMIDIPort");
  auto selectPort = [&](int index) {
    select.getAttributes()->setInt("index", index);
    assert(processor.notify(&select) == kResultOk);
  };
  ProcessData block{};
  block.numSamples = 64;
  selectPort(1);
  assert(sent.empty());
  assert(processor.process(block) == kResultOk);
  assert(sent.size() == 1 && sent[0].destination == 11);
  assert(sent[0].bytes.size() == TRAM8_LEN_FULL);
  sent.clear();
  processor.process(block);
  assert(sent.empty());

  // Latest selection wins, including disabling output before the next block.
  selectPort(0);
  selectPort(-1);
  processor.process(block);
  assert(sent.empty());

  EventList events;
  Event note{};
  note.type = Event::kNoteOnEvent;
  note.noteOn.channel = 0;
  note.noteOn.pitch = 60;
  note.noteOn.velocity = 1.f;
  events.addEvent(note);
  block.inputEvents = &events;
  processor.process(block);
  assert(sent.empty());

  // Re-enabling output synchronizes held notes even with no new MIDI events.
  block.inputEvents = nullptr;
  selectPort(0);
  assert(sent.empty());
  processor.process(block);
  assert(sent.size() == 1 && sent[0].destination == 10);
  uint8_t gates;
  uint16_t dac[TRAM8_NUM_GATES];
  tram8_form_t form;
  assert(tram8_parse(sent[0].bytes.data(), sent[0].bytes.size(), &gates, dac, &form) == 0);
  assert(gates == 1 && dac[0] == (127 << 5));
  sent.clear();
  processor.process(block);
  assert(sent.empty());

  selectPort(1);
  assert(processor.setActive(true) == kResultOk);
  assert(sent.size() == 1 && sent[0].destination == 11);

  sent.clear();
  selectPort(0);
  ParameterChanges changes;
  int32 index;
  changes.addParameterData(tram8::kGateNoteBase, index)->addPoint(0, 13.0 / 128.0, index);
  changes.addParameterData(tram8::kDacModeBase, index)->addPoint(0, 1.0 / 3.0, index);
  events.clear();
  note.noteOn.pitch = 12;
  events.addEvent(note);
  block.inputEvents = &events;
  block.inputParameterChanges = &changes;
  assert(processor.process(block) == kResultOk);
  assert(sent.size() == 1 && sent[0].destination == 10);
  assert(sent[0].bytes.size() == 19 && sent[0].bytes[2] == TRAM8_CMD_STATE_FULL);
  assert(tram8_parse(sent[0].bytes.data(), sent[0].bytes.size(), &gates, dac, &form) == 0);
  assert(form == TRAM8_FORM_FULL && gates == 1 && dac[0] == 0x333);

  changes.clearQueue();
  changes.addParameterData(tram8::kFixedSysEx, index)->addPoint(0, 0.0, index);
  block.inputEvents = nullptr;
  assert(processor.process(block) == kResultOk);
  changes.clearQueue();
  changes.addParameterData(tram8::kFixedSysEx, index)->addPoint(0, 1.0, index);
  sent.clear();
  assert(processor.process(block) == kResultOk);
  assert(sent.size() == 1 && sent[0].bytes.size() == TRAM8_LEN_FULL);

  changes.clearQueue();
  events.clear();
  note.type = Event::kNoteOffEvent;
  note.noteOff.channel = 0;
  note.noteOff.pitch = 12;
  events.addEvent(note);
  block.inputEvents = &events;
  sent.clear();
  assert(processor.process(block) == kResultOk);
  assert(sent.size() == 1 && sent[0].bytes.size() == TRAM8_LEN_FULL);
  assert(tram8_parse(sent[0].bytes.data(), sent[0].bytes.size(), &gates, dac, &form) == 0);
  assert(form == TRAM8_FORM_FULL && gates == 0 && dac[0] == 0x333);

  block.inputEvents = nullptr;
  sent.clear();
  assert(processor.process(block) == kResultOk);
  assert(sent.empty());

  changes.addParameterData(tram8::kFixedSysEx, index)->addPoint(0, 0.0, index);
  assert(processor.process(block) == kResultOk);
  changes.clearQueue();
  events.clear();
  note.type = Event::kNoteOnEvent;
  note.noteOn.channel = 0;
  note.noteOn.pitch = 12;
  note.noteOn.velocity = 1.f;
  events.addEvent(note);
  block.inputEvents = &events;
  sent.clear();
  assert(processor.process(block) == kResultOk);
  assert(sent.size() == 1 && sent[0].bytes.size() == TRAM8_LEN_GATE_TARGET);

  processor.setActive(false);
  processor.terminate();
  std::puts("MIDI port handoff tests passed.");
}
