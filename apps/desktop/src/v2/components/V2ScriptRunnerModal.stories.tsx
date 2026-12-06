import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn, userEvent, within } from "storybook/test";
import V2ScriptRunnerModal from "./V2ScriptRunnerModal";

const meta = {
  title: "V2/Modals/V2ScriptRunnerModal",
  component: V2ScriptRunnerModal,
  tags: ["autodocs"],
  parameters: {
    layout: "fullscreen",
  },
  args: {
    open: true,
    onClose: fn(),
    initialLeft: "tools/parity-harness/fixtures/t_left.txt",
    initialRight: "tools/parity-harness/fixtures/t_right.txt",
  },
} satisfies Meta<typeof V2ScriptRunnerModal>;

export default meta;
type Story = StoryObj<typeof meta>;

export const DefaultTemplate: Story = {
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByTestId("v2/script-runner-modal")).toBeVisible();
    await expect(canvas.getByTestId("v2/script-editor")).toBeVisible();
    await expect(canvas.getByTestId("v2/script-run-btn")).toHaveTextContent("Preview Script");
  },
};

export const DryRunExecuted: Story = {
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await userEvent.click(canvas.getByTestId("v2/script-run-btn"));
    await expect(
      await canvas.findByTestId("v2/script-output", {}, { timeout: 5000 }),
    ).toBeVisible();
  },
};
