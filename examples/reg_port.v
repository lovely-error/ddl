// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/reg_port.ddl -o examples/reg_port.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module reg_port_core (
    input         clk,
    input         rst_n,
    input  [1:0]  cmd_wsalt,
    output [1:0]  cmd_rsalt,
    input  [15:0] cmd_data,
    input  [1:0]  din_wsalt,
    output [1:0]  din_rsalt,
    input  [63:0] din_data,
    output [1:0]  dout_wsalt,
    input  [1:0]  dout_rsalt,
    output [63:0] dout_data
);

  reg [31:0] v_cell;
  reg [1:0] v_state;
  reg [1:0] v_cmd_rsalt_q;
  reg [1:0] v_din_rsalt_q;
  reg [31:0] v_dout_e0;
  reg [31:0] v_dout_e1;
  reg [1:0] v_dout_wsalt_q;

  wire v_cmd_empty = cmd_wsalt == v_cmd_rsalt_q;
  wire v_cmd_ridx = v_cmd_rsalt_q[0] ^ v_cmd_rsalt_q[1];
  wire [7:0] v_cmd_item = v_cmd_ridx ? cmd_data[15:8] : cmd_data[7:0];
  wire v_din_empty = din_wsalt == v_din_rsalt_q;
  wire v_din_ridx = v_din_rsalt_q[0] ^ v_din_rsalt_q[1];
  wire [31:0] v_din_item = v_din_ridx ? din_data[63:32] : din_data[31:0];
  wire v_dout_full = v_dout_wsalt_q == (~dout_rsalt);
  wire v_dout_widx = v_dout_wsalt_q[0] ^ v_dout_wsalt_q[1];
  wire v_in_s0 = v_state == 2'd0;
  wire v_in_s1 = v_state == 2'd1;
  wire v_in_s2 = v_state == 2'd2;
  wire v_fire_s0 = v_in_s0 & (!v_cmd_empty);
  wire v_fire_s1 = v_in_s1 & (!v_din_empty);
  wire v_fire_s2 = v_in_s2 & (!v_dout_full);
  wire v_branch_s0 = v_cmd_item[0];

  assign cmd_rsalt = v_cmd_rsalt_q;
  assign din_rsalt = v_din_rsalt_q;
  assign dout_wsalt = v_dout_wsalt_q;
  assign dout_data = {v_dout_e1, v_dout_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_cell <= 32'd0;
      v_state <= 2'd0;
      v_cmd_rsalt_q <= 2'd0;
      v_din_rsalt_q <= 2'd0;
      v_dout_e0 <= 32'd0;
      v_dout_e1 <= 32'd0;
      v_dout_wsalt_q <= 2'd0;
    end else begin
      v_cell <= (v_fire_s1 ? v_din_item : v_cell);
      v_state <= (((v_fire_s0 | v_fire_s1) | v_fire_s2) ? (v_fire_s0 ? (v_branch_s0 ? 2'd1 : 2'd2) : (v_fire_s1 ? 2'd0 : (v_fire_s2 ? 2'd0 : 2'd0))) : v_state);
      v_cmd_rsalt_q <= (v_fire_s0 ? (v_cmd_rsalt_q ^ (v_cmd_ridx ? 2'd2 : 2'd1)) : v_cmd_rsalt_q);
      v_din_rsalt_q <= (v_fire_s1 ? (v_din_rsalt_q ^ (v_din_ridx ? 2'd2 : 2'd1)) : v_din_rsalt_q);
      v_dout_e0 <= ((v_fire_s2 & (!v_dout_widx)) ? v_cell : v_dout_e0);
      v_dout_e1 <= ((v_fire_s2 & v_dout_widx) ? v_cell : v_dout_e1);
      v_dout_wsalt_q <= (v_fire_s2 ? (v_dout_wsalt_q ^ (v_dout_widx ? 2'd2 : 2'd1)) : v_dout_wsalt_q);
    end
  end

endmodule

module ddl_wport_to_salt_8 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [15:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [7:0]  data_write_in
);

  reg [7:0] v_o_e0;
  reg [7:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_push = receive_en & v_room;

  assign can_receive = v_room;
  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_o_e0 <= 8'd0;
      v_o_e1 <= 8'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_wport_to_salt_32 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [63:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [31:0] data_write_in
);

  reg [31:0] v_o_e0;
  reg [31:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_push = receive_en & v_room;

  assign can_receive = v_room;
  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_o_e0 <= 32'd0;
      v_o_e1 <= 32'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_32 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [63:0] i_data,
    output        has_data,
    input         drop_item,
    output [31:0] data_read_out
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [31:0] v_i_item = v_i_ridx ? i_data[63:32] : i_data[31:0];
  wire v_take = v_has_item & drop_item;

  assign data_read_out = v_i_item;
  assign has_data = v_has_item;
  assign i_rsalt = v_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_rsalt_q <= 2'd0;
    end else begin
      v_rsalt_q <= (v_take ? (v_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_rsalt_q);
    end
  end

endmodule

module reg_port (
    input         clk,
    input         rst_n,
    output        cmd_can_receive,
    input         cmd_receive_en,
    input  [7:0]  cmd_data_write_in,
    output        din_can_receive,
    input         din_receive_en,
    input  [31:0] din_data_write_in,
    output        dout_has_data,
    input         dout_drop_item,
    output [31:0] dout_data_read_out
);

  wire [1:0] cmd_wsalt;
  wire [1:0] cmd_rsalt;
  wire [15:0] cmd_data;
  wire [1:0] din_wsalt;
  wire [1:0] din_rsalt;
  wire [63:0] din_data;
  wire [1:0] dout_wsalt;
  wire [1:0] dout_rsalt;
  wire [63:0] dout_data;

  ddl_wport_to_salt_8 u_cmd_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (cmd_wsalt),
    .o_rsalt       (cmd_rsalt),
    .o_data        (cmd_data),
    .can_receive   (cmd_can_receive),
    .receive_en    (cmd_receive_en),
    .data_write_in (cmd_data_write_in)
  );

  ddl_wport_to_salt_32 u_din_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (din_wsalt),
    .o_rsalt       (din_rsalt),
    .o_data        (din_data),
    .can_receive   (din_can_receive),
    .receive_en    (din_receive_en),
    .data_write_in (din_data_write_in)
  );

  ddl_salt_to_rport_32 u_dout_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (dout_wsalt),
    .i_rsalt       (dout_rsalt),
    .i_data        (dout_data),
    .has_data      (dout_has_data),
    .drop_item     (dout_drop_item),
    .data_read_out (dout_data_read_out)
  );

  reg_port_core u_reg_port_core (
    .clk        (clk),
    .rst_n      (rst_n),
    .cmd_wsalt  (cmd_wsalt),
    .cmd_rsalt  (cmd_rsalt),
    .cmd_data   (cmd_data),
    .din_wsalt  (din_wsalt),
    .din_rsalt  (din_rsalt),
    .din_data   (din_data),
    .dout_wsalt (dout_wsalt),
    .dout_rsalt (dout_rsalt),
    .dout_data  (dout_data)
  );

endmodule
