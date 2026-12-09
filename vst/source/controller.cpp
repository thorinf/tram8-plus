#include "controller.h"
#include "base/source/fstring.h"
#include "cids.h"
#include "midi_engine.h"
#include "pluginterfaces/base/ibstream.h"
#include "plugview.h"
#include "public.sdk/source/vst/vstparameters.h"
#include "state_format.h"

#include <cstdio>
#include <algorithm>

using namespace Steinberg;
using namespace Steinberg::Vst;

namespace tram8 {

tresult PLUGIN_API Controller::initialize(FUnknown* context) {
  tresult result = EditController::initialize(context);
  if (result != kResultOk)
    return result;

  const char* noteNamesCh[] = {"C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"};

  auto* sysexParam = new StringListParameter(STR16("SysEx Updates"), kFixedSysEx);
  sysexParam->appendString(STR16("Efficient"));
  sysexParam->appendString(STR16("Fixed size"));
  sysexParam->getInfo().defaultNormalizedValue = 1.0;
  sysexParam->setNormalized(1.0);
  parameters.addParameter(sysexParam);

  for (int i = 0; i < 8; i++) {
    auto* chParam = new StringListParameter(STR16("Channel"), kGateChannelBase + i);
    chParam->appendString(STR16("Any"));
    for (int ch = 1; ch <= 16; ch++) {
      char buf[16];
      snprintf(buf, sizeof(buf), "Ch %d", ch);
      String128 s;
      Steinberg::String str(buf);
      str.copyTo16(s, 0, 127);
      chParam->appendString(s);
    }
    parameters.addParameter(chParam);

    auto* noteParam = new StringListParameter(STR16("Note"), kGateNoteBase + i);
    noteParam->appendString(STR16("Any"));
    for (int n = 0; n < 128; n++) {
      int octave = (n / 12) - 2;
      char buf[32];
      snprintf(buf, sizeof(buf), "%s%d (%d)", noteNamesCh[n % 12], octave, n);
      String128 s;
      Steinberg::String str(buf);
      str.copyTo16(s, 0, 127);
      noteParam->appendString(s);
    }
    noteParam->setNormalized(noteParam->toNormalized(61 + i));
    parameters.addParameter(noteParam);

    auto* modeParam = new StringListParameter(STR16("DAC Mode"), kDacModeBase + i);
    modeParam->appendString(STR16("Velocity"));
    modeParam->appendString(STR16("Pitch"));
    modeParam->appendString(STR16("CC"));
    modeParam->appendString(STR16("Off"));
    parameters.addParameter(modeParam);

    auto* dacChParam = new StringListParameter(STR16("DAC Channel"), kDacChannelBase + i);
    dacChParam->appendString(STR16("Any"));
    for (int ch = 1; ch <= 16; ch++) {
      char buf[16];
      snprintf(buf, sizeof(buf), "Ch %d", ch);
      String128 s;
      Steinberg::String str(buf);
      str.copyTo16(s, 0, 127);
      dacChParam->appendString(s);
    }
    parameters.addParameter(dacChParam);

    auto* ccParam = new StringListParameter(STR16("CC Number"), kCcNumBase + i);
    for (int cc = 0; cc < 128; cc++) {
      char buf[16];
      snprintf(buf, sizeof(buf), "CC %d", cc);
      String128 s;
      Steinberg::String str(buf);
      str.copyTo16(s, 0, 127);
      ccParam->appendString(s);
    }
    ccParam->setNormalized(ccParam->toNormalized(1));
    parameters.addParameter(ccParam);
  }

  for (int channel = 0; channel < kMidiChannelCount; channel++) {
    for (int cc = 0; cc < kMidiCcCount; cc++) {
      char buf[32];
      snprintf(buf, sizeof(buf), "Ch %d CC %d Value", channel + 1, cc);
      String128 s;
      Steinberg::String str(buf);
      str.copyTo16(s, 0, 127);
      parameters.addParameter(s, nullptr, 0, 0, ParameterInfo::kIsHidden, ccValueParamId(channel, cc));
    }
  }

  return kResultOk;
}

IPlugView* PLUGIN_API Controller::createView(FIDString name) {
  if (strcmp(name, ViewType::kEditor) == 0) {
    return new PlugView(this);
  }
  return nullptr;
}

tresult PLUGIN_API Controller::notify(IMessage* message) {
  if (!message)
    return kInvalidArgument;

  bool portReply = strcmp(message->getMessageID(), "MIDIPort") == 0;
  if (portReply || strcmp(message->getMessageID(), "MidiActivity") == 0) {
    PlugView* view = nullptr;
    {
      std::lock_guard<std::mutex> lock(activeViewMutex);
      view = activeView;
      if (view)
        view->addRef();
    }

    if (view) {
      int64 val = 0;
      if (portReply) {
        if (message->getAttributes()->getInt("index", val) == kResultOk)
          view->setMidiPort(val);
      } else {
        if (message->getAttributes()->getInt("input", val) == kResultOk && val)
          view->flashMidiInput();
        if (message->getAttributes()->getInt("output", val) == kResultOk && val)
          view->flashMidiOutput();
      }
      view->release();
    }
    return kResultOk;
  }

  return EditController::notify(message);
}

tresult PLUGIN_API Controller::setComponentState(IBStream* state) {
  if (!state)
    return kResultFalse;

  int32_t stateWords[MidiEngine::kStateWordCount];
  bool fixedSysEx;
  if (!readStateWords(state, stateWords, &fixedSysEx))
    return kResultFalse;

  setParamNormalized(kFixedSysEx, fixedSysEx ? 1.0 : 0.0);

  for (int i = 0; i < 8; i++) {
    int off = i * MidiEngine::kStateWordsPerGate;
    int32 chVal = stateWords[off + 0];
    int32 noteVal = stateWords[off + 1];
    int32 modeVal = stateWords[off + 2];
    int32 dacChVal = stateWords[off + 3];
    int32 ccNumVal = stateWords[off + 4];

    auto chStep = std::ranges::clamp(int64_t{chVal} + 1, int64_t{0}, int64_t{16});
    auto* chParam = parameters.getParameter(kGateChannelBase + i);
    if (chParam)
      chParam->setNormalized(chParam->toNormalized(chStep));

    auto noteStep = std::ranges::clamp(int64_t{noteVal} + 1, int64_t{0}, int64_t{128});
    auto* noteParam = parameters.getParameter(kGateNoteBase + i);
    if (noteParam)
      noteParam->setNormalized(noteParam->toNormalized(noteStep));

    if (modeVal < 0)
      modeVal = 0;
    if (modeVal >= kDacModeCount)
      modeVal = 0;
    auto* modeParam = parameters.getParameter(kDacModeBase + i);
    if (modeParam)
      modeParam->setNormalized(modeParam->toNormalized(modeVal));

    auto dacChStep = std::ranges::clamp(int64_t{dacChVal} + 1, int64_t{0}, int64_t{16});
    auto* dacChParam = parameters.getParameter(kDacChannelBase + i);
    if (dacChParam)
      dacChParam->setNormalized(dacChParam->toNormalized(dacChStep));

    ccNumVal = std::ranges::clamp(ccNumVal, int32_t{0}, int32_t{127});
    auto* ccParam = parameters.getParameter(kCcNumBase + i);
    if (ccParam)
      ccParam->setNormalized(ccParam->toNormalized(ccNumVal));
  }

  return kResultOk;
}

tresult PLUGIN_API Controller::getMidiControllerAssignment(int32 busIndex,
                                                           int16 channel,
                                                           CtrlNumber midiControllerNumber,
                                                           ParamID& id) {
  if (busIndex == 0 && channel >= 0 && channel < kMidiChannelCount && midiControllerNumber >= 0 &&
      midiControllerNumber < kMidiCcCount) {
    id = ccValueParamId(channel, midiControllerNumber);
    return kResultOk;
  }
  return kResultFalse;
}

} // namespace tram8
