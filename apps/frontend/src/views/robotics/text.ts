// Robotics text in one place: slot names, mount spots and check sentences, all through tk() so the i18n catalog has
// them. The model (@koy/shared robotics) returns codes and values; these turn them into words.
import type { Check, CheckCode, SlotKey, VirtualBase, VirtualSensor } from '@koy/shared';
import { tk } from '../../i18n';

type T = (text: string, vars?: Record<string, string | number>) => string;

export const SLOT_TEXT: Record<SlotKey, string> = {
  frame: tk('Frame'), battery: tk('Battery'), brain: tk('Brain'), motor: tk('Motors'), wheel: tk('Wheels'), driver: tk('Motor driver'),
  buck: tk('5 V supply'), estop: tk('E-stop'), bump: tk('Bumper'), front: tk('Front sensor'), down: tk('Down camera'), imu: tk('IMU'), extra: tk('Extra'),
};

/** Mount spots: `slot:spot` → [label, why it suits]. */
export const MOUNT_TEXT: Record<string, [string, string]> = {
  'front:front-center': [tk('Front centre'), tk('Clear view ahead and above the bumper; both front corners are covered.')],
  'front:front-left': [tk('Front left corner'), tk('Covers the left corner well.')],
  'front:top-mast': [tk('On a mast'), tk('Sees over low objects.')],
  'down:under-front': [tk('Under the front'), tk('Sees a floor tag before the wheels reach it.')],
  'down:under-center': [tk('Under the centre'), tk('Least blur when turning.')],
  'imu:on-battery': [tk('Centre, on the battery'), tk('On the turning axis: turning adds no false acceleration.')],
  'imu:front-right': [tk('Front right'), tk('Out of the way of other parts.')],
  'battery:center-low': [tk('Centre, low'), tk('The heaviest part sits between the drive wheels, so they keep their grip.')],
  'battery:rear': [tk('Rear'), tk('Frees the centre for a payload tray.')],
  'brain:front-right': [tk('Front right'), tk('Short cables to the camera and the ToF.')],
  'brain:rear-right': [tk('Rear right'), tk('Further from motor noise.')],
  'driver:rear-left': [tk('Rear left, by the battery'), tk('Short, thick power wires to the battery and motors.')],
  'driver:front-left': [tk('Front left'), tk('Easier to reach for wiring.')],
  'buck:by-battery': [tk('Next to the battery'), tk('Short wire from the battery.')],
  'estop:rear-top': [tk('Rear, on top'), tk('Easy to hit as the robot drives away from you.')],
  'estop:front-top': [tk('Front, on top'), tk('Easy to hit as it comes toward you.')],
  'bump:front-edge': [tk('Front edge, low'), tk('Touches an obstacle first, below the ToF.')],
  'extra:top-mast': [tk('On a mast'), tk('A full 360° view over every other part.')],
  'extra:front-low': [tk('Front, low'), tk('Sees low obstacles.')],
  'extra:rear-center': [tk('Rear centre'), tk('Covers reversing.')],
};

const CHECK_TEXT: Record<CheckCode, string> = {
  missing: tk('Missing: {slots}'),
  'hub-has-wheels': tk('Hub motors have their own wheels: remove the extra wheels'),
  'motor-overvolted': tk('{motorV} V motors on a {batteryV} V battery would overheat'),
  'motor-undervolted': tk('{motorV} V motors on {batteryV} V run at about half speed'),
  'battery-current': tk('Motors can pull {motorA} A; the battery allows {batteryA} A'),
  'driver-voltage-margin': tk('Driver rated to {driverV} V; a charged pack reaches {chargedV} V: check the datasheet'),
  'driver-voltage': tk('Driver max {driverV} V is below the {chargedV} V of a charged battery'),
  'hub-needs-bldc': tk('Hub motors need a BLDC driver'),
  'bldc-brushed': tk("A BLDC driver can't run brushed motors"),
  'driver-current': tk("Driver {driverA} A is below the motors' {motorA} A stall current"),
  'no-5v': tk('No 5 V supply for the electronics: add a buck converter'),
  'no-estop': tk('No e-stop: motion stays locked until one cuts motor power'),
  'no-bumper': tk('No bumper: only the ToF can catch a collision'),
  pins: tk('Needs {need} pins; the brain has about {have} free'),
  'i2c-clash': tk('{count} parts at I2C address {address}: give one a new address at boot'),
  'frame-strength': tk('The frame is rated {ratedKg} kg; the goal is {goalKg} kg'),
  'motor-payload': tk('The motors can move about {canKg} kg of payload; the goal is {goalKg} kg'),
  runtime: tk('Runs about {hours} h; the goal is {goalHours} h'),
  speed: tk('Top speed {speed} m/s; the goal is {goalSpeed} m/s'),
  'outdoor-wheels': tk('Small wheels struggle outdoors: try pneumatic wheels'),
  'outdoor-plywood': tk('Plywood swells outdoors when wet'),
  'imu-off-axis': tk('IMU is {cm} cm off the turning axis: heading gets noisy on turns'),
  'front-set-back': tk('Front sensor is {cm} cm back from the front edge: the body blocks part of its view'),
  'front-off-center': tk('Front sensor is {cm} cm off centre: the far front corner is blind'),
  'front-high': tk('Front sensor is over 25 cm up: it misses low obstacles'),
  'down-late': tk('Down camera is behind the front: it sees floor tags later'),
  'estop-reach': tk('E-stop is {cm} cm in from the edge: hard to reach in a hurry'),
  'driver-near-brain': tk('Motor driver is {cm} cm from the brain: electrical noise'),
  'camera-cable': tk('Camera cable is about {cm} cm: check the signal'),
  'lidar-low': tk('Lidar sits low: the robot body blocks part of its view'),
  overlap: tk('{a} overlaps {b}'),
  overhang: tk('{slot} hangs over the edge of the deck'),
  'weight-forward': tk('Weight sits {cm} cm toward the front{when}: less grip on the drive wheels'),
  'weight-back': tk('Weight sits {cm} cm toward the rear{when}: less grip on the drive wheels'),
  'weight-side': tk('Weight sits {cm} cm to the {side}{when}: the robot pulls to one side'),
  tall: tk('Tall for its width (centre of gravity {cgCm} cm up, track {trackCm} cm): may tip in fast turns'),
};

/** A check as a sentence in the user's language. */
export function checkText(t: T, c: Check): string {
  const slot = (k: string) => t(SLOT_TEXT[k as SlotKey] ?? k);
  const v: Record<string, string | number> = { ...c.vars };
  if (c.code === 'missing') v.slots = String(c.vars.slots).split(',').map(slot).join(', ');
  if (c.code === 'overlap') { v.a = slot(String(c.vars.a)); v.b = slot(String(c.vars.b)); }
  if (c.code === 'overhang') v.slot = slot(String(c.vars.slot));
  if (c.vars.when !== undefined) v.when = c.vars.when === 'empty' ? t(tk(' when empty')) : '';
  if (c.vars.side !== undefined) v.side = c.vars.side === 'left' ? t(tk('left')) : t(tk('right'));
  return t(CHECK_TEXT[c.code], v);
}

export const SENSOR_TEXT: Record<VirtualSensor, string> = {
  tof: tk('ToF 8×8'), camf: tk('Camera, forward'), camd: tk('Camera, down'), lidar: tk('2D lidar'), imu: tk('IMU'), bump: tk('Bumper'), enc: tk('Wheel encoders'),
};
export const BASE_TEXT: Record<VirtualBase, string> = { 'two-wheel': tk('2-wheel base'), 'four-wheel': tk('4-wheel base'), arm: tk('Arm on a base') };
export const MATERIAL_NOTE: Record<string, string> = {
  aluminium: tk('Stiff, easy to change'), steel: tk('Strong, heavy, needs welding'), plywood: tk('Cheap, swells when wet'), pla: tk('Fast to try, creeps under load'),
};
